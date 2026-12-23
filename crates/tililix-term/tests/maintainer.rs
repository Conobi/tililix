//! The search maintainer against a real engine terminal, with no display:
//! the copy equals what the terminal reads, through output, resizes, the
//! alternate screen, floods, erasure, panics and corrupt chunks.
//!
//! Waits are on conditions (the maintainer's own `settled`, an event, a
//! counter), never on fixed sleeps.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tililix_core::bench::LockSite;
use tililix_core::search::matches::MatchSet;
use tililix_core::search::progress::{Progress, Why};
use tililix_engine::storage::batch::{MaintainBudget, WorkRemaining};
use tililix_engine::storage::{
    BlockCache, LineCell, LineId, LineResume, LocateLimits, Pos, ReadLimits, ScreenKey,
    DEFAULT_CACHE_BYTES,
};
use tililix_term::maintainer::{
    Command, Config, CopyDump, Event, Hook, Maintainer, MarksUpdate, MatchesUpdate, Permits,
};
use tililix_term::shared::TerminalShared;
use tililix_term::term::{Term, TermConfig};

/// The first line id a terminal hands out.
const BASE: u64 = 1 << 48;

/// A pane's terminal, its maintainer, and the events it posted.
struct Pane {
    shared: Arc<TerminalShared>,
    m: Maintainer,
    rx: Receiver<Event>,
    seen: Seen,
}

/// The newest event of each kind.
#[derive(Default)]
struct Seen {
    matches: Option<MatchesUpdate>,
    marks: Option<MarksUpdate>,
    /// Marks events received, however many were replaced by newer ones.
    marks_posts: usize,
    progress: Option<(u64, Progress)>,
}

/// Sleeps until `cond` holds; panics after twenty seconds.
fn wait_until(what: &str, cond: impl FnMut() -> bool) {
    tililix_term::maintainer::wait_until(what, Duration::from_secs(20), cond);
}

/// A pane keeping `scrollback` lines of history.
fn shared_keeping(rows: usize, cols: usize, scrollback: usize) -> Arc<TerminalShared> {
    let config = TermConfig {
        scrollback_lines: scrollback,
        ..TermConfig::test(
            u16::try_from(rows).expect("rows"),
            u16::try_from(cols).expect("cols"),
        )
    };
    TerminalShared::new(Term::new(config).expect("term"))
}

/// A pane that keeps more history than any test prints.
fn new_shared(rows: usize, cols: usize) -> Arc<TerminalShared> {
    shared_keeping(rows, cols, 2_000_000)
}

/// Resizes the pane as a window does.
fn resize(shared: &TerminalShared, rows: usize, cols: usize) {
    shared
        .with_terminal(LockSite::Other, |t| {
            t.resize(
                u16::try_from(rows).expect("rows"),
                u16::try_from(cols).expect("cols"),
            )
            .expect("resize");
        })
        .expect("lock");
}

/// Runs the idle maintenance (width scans, compression) until nothing is left.
fn maintain_all(shared: &TerminalShared) {
    loop {
        let left = shared
            .with_terminal(LockSite::Other, |t| t.maintain(MaintainBudget::IDLE))
            .expect("lock");
        if left == WorkRemaining::NONE {
            break;
        }
    }
}

fn feed(shared: &TerminalShared, text: &str) {
    // As the parse thread does: feed, then count the feed under the same guard.
    let mut guard = shared.lock().expect("lock");
    guard.feed(text.as_bytes());
    guard.note_fed(text.len());
    guard.release();
}

#[test]
fn width_steps_with_a_prompt_in_history_never_rebuild_the_copy() {
    let mut pane = Pane::new(8, 40);
    feed_lines(&pane.shared, 0..30_000);
    // A two-line prompt whose command line is longer than the screen is high
    // once the width shrinks: its start moves into history.
    feed(&pane.shared, &format!("{PROMPT}{}", "x".repeat(190)));
    pane.settle();
    assert_eq!(pane.m.stats().clears, 0, "the first read is no rebuild");
    for cols in [20, 18, 16, 14, 12] {
        resize_and_redraw(&mut pane, 8, cols);
        assert_eq!(pane.m.stats().clears, 0, "a rebuild at {cols} columns");
    }
    assert!(
        pane.m.stats().cut_backs > 0,
        "the redraws rewrote history lines"
    );
    assert_copy_is_fresh(&pane);
    pane.search("needle");
    assert_matches_are_fresh(&pane);
    assert_eq!(pane.m.stats().clears, 0, "no rebuild at the end");
}

/// Line `n`: every seventh one wraps, every tenth says NEEDLE.
fn text(n: usize) -> String {
    let tag = if n.is_multiple_of(10) { " NEEDLE" } else { "" };
    if n.is_multiple_of(7) {
        format!("Row {n} {}{tag}", "w".repeat(150))
    } else {
        format!("Row {n} the quick brown fox{tag}")
    }
}

fn feed_lines(shared: &TerminalShared, range: std::ops::Range<usize>) {
    let mut chunk = String::new();
    for n in range {
        chunk.push_str(&text(n));
        chunk.push_str("\r\n");
        if chunk.len() > 48 * 1024 {
            feed(shared, &chunk);
            chunk.clear();
        }
    }
    feed(shared, &chunk);
}

impl Pane {
    fn on(shared: Arc<TerminalShared>, cfg: Config) -> Pane {
        let (tx, rx) = mpsc::channel();
        let m = Maintainer::spawn_with(
            shared.clone(),
            Box::new(move |e| {
                let _ = tx.send(e);
            }),
            cfg,
        )
        .expect("maintainer");
        Pane {
            shared,
            m,
            rx,
            seen: Seen::default(),
        }
    }

    fn new(rows: usize, cols: usize) -> Pane {
        Pane::on(new_shared(rows, cols), test_config())
    }

    /// Pokes and waits until the copy is current and everything is posted.
    fn settle(&mut self) {
        self.m.poke();
        self.settle_quietly();
    }

    fn settle_quietly(&mut self) {
        wait_until("the maintainer settles", || self.m.settled());
        self.pump();
    }

    fn pump(&mut self) {
        for event in self.rx.try_iter() {
            match event {
                Event::Matches(u) => self.seen.matches = Some(u),
                Event::Marks(u) => {
                    self.seen.marks = Some(u);
                    self.seen.marks_posts += 1;
                }
                Event::Progress(u) => self.seen.progress = Some((u.generation, u.state)),
            }
        }
    }

    fn dump(&self) -> CopyDump {
        let (tx, rx) = mpsc::channel();
        self.m.send(Command::Hook(Hook::Dump(tx)));
        rx.recv_timeout(Duration::from_secs(20)).expect("a dump")
    }

    /// Opens the card and sets `needle`; waits for the answer.
    fn search(&mut self, needle: &str) -> u64 {
        let generation = self.m.set_needle(needle.as_bytes().to_vec());
        self.settle_quietly();
        generation
    }

    fn set(&self) -> Arc<MatchSet> {
        self.seen
            .matches
            .as_ref()
            .expect("a match set")
            .matches
            .clone()
    }
}

/// Fast timers, the production scan step, private permits.
fn test_config() -> Config {
    Config {
        post_period: Duration::ZERO,
        marks_stable: Duration::ZERO,
        marks_interval: Duration::ZERO,
        hidden_period: Duration::ZERO,
        permits: Permits::new(2),
        ..Config::default()
    }
}

/// [`test_config`] drawing on `permits`.
fn test_config_with(permits: &Arc<Permits>) -> Config {
    Config {
        permits: permits.clone(),
        ..test_config()
    }
}

/// The history lines and the tail as the terminal reads them now, lowercase.
struct Fresh {
    first_line: u64,
    end_line: u64,
    history: Vec<u8>,
    tail: Vec<u8>,
}

/// Reads lines `from..to` of the pane (sealed ones from the snapshot, the rest from the tail copy).
fn read_range(t: &mut Term, from: u64, to: u64) -> Vec<u8> {
    let e = t.engine_mut();
    let snap = e.history_snapshot();
    let screen = e.screens().get(ScreenKey::Primary);
    let mem = screen
        .lines_from(e.screens().tables(), snap.sealed_end(), usize::MAX)
        .expect("tail");
    let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
    let (mut at, mut resume) = (from, LineResume::default());
    let mut out = Vec::new();
    let mut deferred = 0;
    while at < to {
        let limits = ReadLimits {
            max_lines: usize::try_from(to - at).unwrap_or(usize::MAX),
            max_bytes: 1 << 20,
            max_blocks_decoded: 8,
        };
        let mut text = String::new();
        let pos = Pos {
            line: LineId::ORIGIN.saturating_add(at - LineId::ORIGIN.get()),
            off: 0,
        };
        let read = if at < snap.sealed_end().get() {
            snap.read_lines(pos, &limits, resume, &mut cache, &mut text)
        } else {
            mem.read_lines(pos, &limits, resume, &mut cache, &mut text)
        }
        .expect("read_lines");
        // The maintainer joins the pieces of a line the engine cut: a piece that continues loses
        // its newline, and the empty lines that keep the ids consecutive follow the joined line.
        let mut line = at;
        let mut rest = text.as_str();
        while let Some(i) = rest.find('\n') {
            out.extend_from_slice(&rest.as_bytes()[..i]);
            let id = LineId::ORIGIN.saturating_add(line - LineId::ORIGIN.get());
            let continues = if line < snap.sealed_end().get() {
                snap.continues(id)
            } else {
                mem.continues(id)
            }
            .expect("continues");
            if continues {
                deferred += 1;
            } else {
                out.extend(std::iter::repeat_n(
                    b'\n',
                    1 + std::mem::take(&mut deferred),
                ));
            }
            rest = &rest[i + 1..];
            line += 1;
        }
        out.extend_from_slice(rest.as_bytes());
        (at, resume) = (read.next_line.get(), read.next);
        if text.is_empty() && !read.decode_pending {
            break;
        }
    }
    out
}

fn fresh(shared: &TerminalShared) -> Fresh {
    shared
        .with_terminal(LockSite::Other, |t| {
            let st = t.engine().screens().get(ScreenKey::Primary).history_state();
            let (first_line, end_line) = (st.first_line.get(), st.frozen_end.get());
            let mut history = read_range(t, first_line, end_line);
            let mut tail = read_range(t, end_line, u64::MAX);
            history.make_ascii_lowercase();
            tail.make_ascii_lowercase();
            Fresh {
                first_line,
                end_line,
                history,
                tail,
            }
        })
        .expect("lock")
}

/// The copy holds exactly the terminal's history lines (and its tail).
fn assert_copy_is_fresh(pane: &Pane) {
    let fresh = fresh(&pane.shared);
    let dump = pane.dump();
    if fresh.history.is_empty() {
        // Erased history: an empty copy, wherever it was left.
        assert!(dump.text.is_empty(), "text left of erased history");
        assert_eq!(dump.tail_first_line, fresh.end_line);
        assert!(
            dump.tail == fresh.tail,
            "the tail differs from a fresh read"
        );
        return;
    }
    // A chunk only partly pruned stays whole, so the copy may start a little
    // below the first live line; from there on it is the terminal's text.
    let start = dump.coverage.newest.start;
    assert!(start <= fresh.first_line, "copy start {start}");
    assert!(fresh.first_line - start < 2_000, "copy starts far below");
    assert_eq!(dump.coverage.newest.end, fresh.end_line, "copy end");
    assert!(dump.gap.is_none(), "no gap left");
    let extra = dump.text.len() - dump.text.len().min(fresh.history.len());
    assert!(
        dump.text[extra..] == fresh.history[..],
        "the copy's text differs from a fresh read ({} vs {} bytes)",
        dump.text.len(),
        fresh.history.len()
    );
    assert_eq!(
        dump.text[..extra].iter().filter(|&&b| b == b'\n').count() as u64,
        fresh.first_line - start,
        "only whole pruned lines are left over"
    );
    assert_eq!(dump.tail_first_line, fresh.end_line);
    assert!(
        dump.tail == fresh.tail,
        "the tail differs from a fresh read"
    );
}

/// Overlapping occurrences of `needle` in the text, per line, as keys.
fn brute_force(
    history: &[u8],
    tail: &[u8],
    first_line: u64,
    end_line: u64,
    needle: &[u8],
) -> usize {
    let count = |text: &[u8]| {
        let mut n = 0;
        for line in text.split(|&b| b == b'\n') {
            n += line.windows(needle.len()).filter(|w| *w == needle).count();
        }
        n
    };
    let _ = (first_line, end_line);
    count(history) + count(tail)
}

#[test]
fn copy_equals_a_fresh_read_after_output() {
    let mut pane = Pane::new(24, 80);
    feed_lines(&pane.shared, 0..3_000);
    pane.settle();
    assert_copy_is_fresh(&pane);
    feed_lines(&pane.shared, 3_000..9_000);
    pane.settle();
    assert_copy_is_fresh(&pane);
    assert_eq!(pane.m.stats().clears, 0);
}

#[test]
fn resize_width_and_height_leave_the_copy_bit_identical() {
    let mut pane = Pane::new(24, 80);
    feed_lines(&pane.shared, 0..4_000);
    pane.settle();
    let before = pane.dump().text;
    for (rows, cols) in [(24, 50), (10, 50), (30, 120), (24, 80)] {
        resize(&pane.shared, rows, cols);
        pane.settle();
        assert_copy_is_fresh(&pane);
    }
    // Let the idle maintenance finish: the lines keep their text throughout.
    maintain_all(&pane.shared);
    pane.settle();
    assert_copy_is_fresh(&pane);
    assert_eq!(pane.dump().text, before, "same text after the round trip");
}

#[test]
fn search_matches_equal_a_brute_force_count() {
    let mut pane = Pane::new(24, 80);
    feed_lines(&pane.shared, 0..6_000);
    pane.settle();
    pane.search("needle");
    let f = fresh(&pane.shared);
    let want = brute_force(&f.history, &f.tail, f.first_line, f.end_line, b"needle");
    let set = pane.set();
    assert_eq!(set.len(), want);
    assert!(set.complete());
    assert_eq!(pane.seen.progress.map(|p| p.1), Some(Progress::Complete));
    // New output is matched without a new scan.
    let scans = pane.m.stats().scans_started;
    feed_lines(&pane.shared, 6_000..6_500);
    pane.settle();
    let f = fresh(&pane.shared);
    let want = brute_force(&f.history, &f.tail, f.first_line, f.end_line, b"needle");
    assert_eq!(pane.set().len(), want);
    assert_eq!(pane.m.stats().scans_started, scans);
    // A smaller needle answers from the copy at once.
    pane.m.set_needle(b"quick brown".to_vec());
    pane.settle_quietly();
    let f = fresh(&pane.shared);
    let want = brute_force(
        &f.history,
        &f.tail,
        f.first_line,
        f.end_line,
        b"quick brown",
    );
    assert_eq!(pane.set().len(), want.min(10_000 + 30));
}

#[test]
fn matches_resolve_to_the_right_rows_after_a_resize() {
    let mut pane = Pane::new(24, 80);
    feed_lines(&pane.shared, 0..3_000);
    pane.settle();
    pane.search("needle");
    resize(&pane.shared, 20, 37);
    pane.settle();
    let set = pane.set();
    assert!(set.history_len() > 100);
    let mut checked = 0;
    for i in (0..set.len()).step_by(7) {
        let key = set.get(i).expect("key");
        if key.line
            >= pane
                .seen
                .matches
                .as_ref()
                .expect("m")
                .matches
                .covered_from()
            && i >= set.history_len()
        {
            continue; // the tail's ids name screen lines, resolved elsewhere
        }
        pane.shared
            .with_terminal(LockSite::Other, |t| {
                let e = t.engine_mut();
                let snap = e.history_snapshot();
                let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
                while !matches!(snap.total_rows(37, &mut cache), Ok(rc) if rc.exact) {
                    snap.advance_widths(
                        37,
                        tililix_engine::storage::WidthStep {
                            max_scan_bytes: 1 << 20,
                        },
                    );
                }
                let line = LineId::ORIGIN.saturating_add(key.line - LineId::ORIGIN.get());
                let mut cell = Vec::new();
                let located = snap
                    .locate(
                        37,
                        line,
                        &[key.byte as usize],
                        &LocateLimits {
                            max_scan_bytes: 1 << 20,
                        },
                        &mut cache,
                        &mut cell,
                    )
                    .expect("locate");
                assert!(located.complete);
                let Some(LineCell::At { row, col, .. }) = cell.first().copied() else {
                    panic!("pruned")
                };
                // The row is `start` rows into the line: the match is `start` rows of 37 cells
                // and `col` cells in (the text is ASCII).
                let (back, start) = snap
                    .line_of_row(37, row, &mut cache)
                    .expect("row")
                    .expect("a row of a line");
                assert_eq!(back, line, "row {row} belongs to line {}", key.line);
                assert_eq!(
                    u64::from(start) * 37 + u64::from(col),
                    u64::from(key.byte),
                    "line {} byte {} resolved to row {row} col {col}",
                    key.line,
                    key.byte
                );
            })
            .expect("lock");
        checked += 1;
    }
    assert!(checked > 30, "only {checked} matches checked");
}

#[test]
fn alt_screen_up_keeps_primary_copy_and_probes_primary() {
    let mut pane = Pane::new(24, 80);
    feed_lines(&pane.shared, 0..3_000);
    pane.settle();
    let before = pane.dump();
    pane.search("needle");
    feed(&pane.shared, "\x1b[?1049h");
    for n in 0..40 {
        feed(
            &pane.shared,
            &format!("\x1b[{};1Hfull screen app line {n} NEEDLE", n % 24 + 1),
        );
    }
    pane.settle();
    let during = pane.dump();
    assert_eq!(during.text, before.text, "the primary copy is untouched");
    assert_eq!(during.coverage, before.coverage);
    assert_eq!(
        pane.seen.matches.as_ref().expect("m").screen,
        ScreenKey::Alternate
    );
    let stats = pane.m.stats();
    assert_eq!(stats.probes, stats.turns, "one probe per turn");
    assert_copy_is_fresh(&pane);
    feed(&pane.shared, "\x1b[?1049l");
    feed_lines(&pane.shared, 3_000..3_300);
    pane.settle();
    assert_eq!(
        pane.seen.matches.as_ref().expect("m").screen,
        ScreenKey::Primary
    );
    assert_copy_is_fresh(&pane);
}

#[test]
fn the_card_finds_text_in_the_alternate_screen_and_primary_matches_return() {
    let mut pane = Pane::new(24, 80);
    feed_lines(&pane.shared, 0..1_000);
    pane.settle();
    pane.search("needle");
    let primary: Vec<_> = {
        let set = pane.set();
        (0..set.len()).filter_map(|i| set.get(i)).collect()
    };
    assert!(primary.len() > 50);
    assert_eq!(
        pane.seen.matches.as_ref().expect("m").screen,
        ScreenKey::Primary
    );
    // A full-screen program: a line on row 3, and a soft-wrapped line from
    // row 10 whose needle sits on its second row.
    feed(&pane.shared, "\x1b[?1049h\x1b[2J\x1b[3;5Hone NEEDLE here");
    feed(
        &pane.shared,
        &format!("\x1b[10;1H{}Needle tail", "x".repeat(78)),
    );
    pane.settle();
    let seen = pane.seen.matches.clone().expect("m");
    assert_eq!(seen.screen, ScreenKey::Alternate);
    let keys: Vec<_> = (0..seen.matches.len())
        .filter_map(|i| seen.matches.get(i))
        .map(|k| (k.line, k.byte))
        .collect();
    // Row 3 is screen row 2 (0-based): text starts at column 5.
    assert_eq!(
        keys,
        vec![(2, 8), (9, 78)],
        "line = first row, byte = offset"
    );
    assert_eq!(
        pane.seen.progress.map(|p| p.1),
        Some(Progress::Complete),
        "the alternate screen is always whole"
    );
    // The program draws something else: the answer follows it.
    feed(&pane.shared, "\x1b[2J\x1b[1;1Hno hits");
    pane.settle();
    assert!(pane.seen.matches.as_ref().expect("m").matches.is_empty());
    feed(&pane.shared, "\x1b[?1049l");
    pane.settle();
    let back = pane.seen.matches.clone().expect("m");
    assert_eq!(back.screen, ScreenKey::Primary);
    let again: Vec<_> = (0..back.matches.len())
        .filter_map(|i| back.matches.get(i))
        .collect();
    assert_eq!(again, primary, "the primary matches come back unchanged");
}

/// Counters added by `pokes` single-line outputs on a pane with `history`
/// lines, after the copy has caught up.
fn quiet_cost(history: usize, pokes: usize) -> (u64, u64, u64, u64) {
    // No turn budget: a loaded machine must not cut a turn short, which
    // would add a follow-up turn to the count.
    let cfg = Config {
        turn_budget: Duration::from_secs(3600),
        ..test_config()
    };
    let mut pane = Pane::on(new_shared(24, 80), cfg);
    let plain: String = (0..history).map(|n| format!("plain {n}\r\n")).collect();
    feed(&pane.shared, &plain);
    pane.settle();
    let a = pane.m.stats();
    for n in 0..pokes {
        feed(&pane.shared, &format!("poke {n}\r\n"));
        pane.settle();
    }
    let b = pane.m.stats();
    (
        b.turns - a.turns,
        b.probes - a.probes,
        b.cut_backs - a.cut_backs,
        b.lines_read - a.lines_read,
    )
}

#[test]
fn probe_cost_stays_flat_as_history_grows() {
    let small = quiet_cost(2_000, 20);
    let large = quiet_cost(60_000, 20);
    assert_eq!(small, large, "per-poke work does not depend on the history");
    let (turns, probes, cuts, lines) = large;
    assert_eq!(turns, 20, "one turn per poke");
    assert_eq!(probes, turns, "one probe per turn");
    assert_eq!(cuts, 0, "no cut-back without a rewrite");
    assert_eq!(lines, 20, "one new line per poke, nothing else read");
}

/// Compresses the terminal's cold history (and scans its widths) until none is left.
fn compress_all(shared: &TerminalShared) {
    maintain_all(shared);
}

#[test]
fn maintainer_reads_compressed_history_and_leaves_it_compressed() {
    let shared = new_shared(24, 80);
    feed_lines(&shared, 0..12_000);
    compress_all(&shared);
    let before = shared
        .with_terminal(LockSite::Other, |t| {
            t.engine()
                .screens()
                .get(ScreenKey::Primary)
                .history_state()
                .stored_bytes
        })
        .expect("lock");
    let mut pane = Pane::on(shared.clone(), test_config());
    pane.settle();
    assert_copy_is_fresh(&pane);
    let after = shared
        .with_terminal(LockSite::Other, |t| {
            t.engine()
                .screens()
                .get(ScreenKey::Primary)
                .history_state()
                .stored_bytes
        })
        .expect("lock");
    assert_eq!(after, before, "the reads changed no stored block");

    // Idle compression racing a catch-up: output, then steps while it reads.
    feed_lines(&shared, 12_000..18_000);
    pane.m.poke();
    while !pane.m.settled() {
        compress_all(&shared);
    }
    pane.settle();
    assert_copy_is_fresh(&pane);
}

#[test]
fn a_scan_does_not_starve_a_turn() {
    let shared = new_shared(24, 80);
    feed_lines(&shared, 0..40_000);
    // The hook parks the thread inside the scan, after its third step, until
    // the test has queued new output; a step before the scan ends must find
    // the new lines read. The turn budget is raised so that a loaded machine
    // cannot cut that turn short.
    let (reached_tx, reached_rx) = mpsc::channel();
    let (go_tx, go_rx) = mpsc::channel::<()>();
    let go_rx = parking_lot::Mutex::new(go_rx);
    let base = Arc::new(AtomicU64::new(0));
    let read_at_step = Arc::new(AtomicU64::new(u64::MAX));
    let (hook_base, hook_read) = (base.clone(), read_at_step.clone());
    let cfg = Config {
        scan_step_bytes: 1,
        turn_budget: Duration::from_secs(10),
        after_step: Some(Arc::new(move |stats| match stats.scan_steps {
            3 => {
                hook_base.store(stats.lines_read, Ordering::SeqCst);
                let _ = reached_tx.send(());
                let _ = go_rx.lock().recv();
            }
            step if step > 3 && stats.lines_read >= hook_base.load(Ordering::SeqCst) + 40 => {
                hook_read.fetch_min(step, Ordering::SeqCst);
            }
            _ => {}
        })),
        ..test_config()
    };
    let mut pane = Pane::on(shared.clone(), cfg);
    pane.settle();
    let chunks = pane.m.stats().chunks;
    assert!(chunks > 50, "chunks: {chunks}");
    // A needle that is nowhere: the scan walks every chunk, one per step.
    pane.m.set_needle(b"zzz".to_vec());
    reached_rx.recv().expect("the scan reached its third step");
    feed_lines(&shared, 40_000..40_050);
    pane.m.poke();
    go_tx.send(()).expect("release the scan");
    pane.settle_quietly();
    let read_at = read_at_step.load(Ordering::SeqCst);
    assert!(
        read_at < chunks,
        "the turn ran inside the scan: step {read_at} of {chunks}"
    );
    assert_copy_is_fresh(&pane);
    assert_eq!(pane.seen.progress.map(|p| p.1), Some(Progress::Complete));
}

#[test]
fn hidden_pane_flood_catches_up_through_a_chain_of_turns() {
    let shared = new_shared(24, 80);
    feed_lines(&shared, 0..80_000);
    let permits = Permits::new(2);
    let cfg = Config {
        hidden_period: Duration::from_secs(3600),
        permits: permits.clone(),
        ..test_config()
    };
    let (tx, _rx) = mpsc::channel::<Event>();
    let m = Maintainer::spawn_with(shared.clone(), Box::new(move |e| drop(tx.send(e))), cfg)
        .expect("maintainer");
    m.set_visible(false);
    m.poke();
    wait_until("the chain ends", || m.settled());
    let stats = m.stats();
    assert!(stats.turns > 5, "a chain of turns: {}", stats.turns);
    assert_eq!(permits.peak(), 1, "the chain held one permit");
    assert_eq!(permits.held(), 0, "and gave it back");
    let mut pane = Pane {
        shared,
        m,
        rx: _rx,
        seen: Seen::default(),
    };
    assert_copy_is_fresh(&pane);
    pane.pump();
}

/// Turns taken, and the time they took, by a pane that gets `bursts` bursts
/// of 100 one-line outputs with a poke after each (no pauses), the copy
/// being allowed to settle between bursts. Each burst is far below a
/// flood, so only the pane's poke schedule decides how many turns run.
/// Turns taken over `bursts` bursts of `pokes` outputs each, on a virtual
/// clock that moves one `period` between bursts and nowhere else.
fn turns_for_bursts(visible: bool, bursts: u32, pokes: u32) -> u64 {
    let period = Duration::from_secs(3600);
    let clock = Arc::new(AtomicU64::new(0));
    let shared = new_shared(24, 80);
    feed_lines(&shared, 0..200);
    let mut pane = Pane::on(
        shared,
        Config {
            hidden_period: period,
            clock: Some(clock.clone()),
            ..test_config()
        },
    );
    pane.m.set_visible(visible);
    pane.settle();
    let before = pane.m.stats().turns;
    for burst in 0..bursts {
        clock.fetch_add(period.as_nanos() as u64, Ordering::AcqRel);
        for n in 0..pokes {
            feed(&pane.shared, &format!("output {burst} {n}\r\n"));
            pane.m.poke();
            pane.settle_quietly();
        }
    }
    // One more period: the last window opens and the copy catches up.
    clock.fetch_add(period.as_nanos() as u64, Ordering::AcqRel);
    pane.settle();
    assert_copy_is_fresh(&pane);
    pane.m.stats().turns - before
}

#[test]
fn a_hidden_pane_under_continuous_output_takes_a_turn_at_most_once_a_period() {
    let (bursts, pokes) = (10, 10);
    let hidden = turns_for_bursts(false, bursts, pokes);
    let visible = turns_for_bursts(true, bursts, pokes);
    // One turn per period, for the first poke after the clock moved.
    assert_eq!(hidden, u64::from(bursts) + 1, "a hidden pane's turns");
    assert!(
        visible >= u64::from(bursts * pokes),
        "a visible pane answers every poke: {visible} turns"
    );
}

#[test]
fn catch_ups_never_hold_more_than_the_permits() {
    let permits = Permits::new(2);
    let mut panes: Vec<Pane> = (0..4)
        .map(|_| {
            let shared = new_shared(24, 80);
            feed_lines(&shared, 0..30_000);
            Pane::on(
                shared,
                Config {
                    permits: permits.clone(),
                    ..test_config()
                },
            )
        })
        .collect();
    for pane in &mut panes {
        pane.settle();
    }
    assert!(permits.peak() <= 2, "never more than two chains at once");
    assert_eq!(permits.held(), 0);
    for pane in &panes {
        assert_copy_is_fresh(pane);
    }
}

#[test]
fn a_visible_pane_catches_up_while_hidden_panes_hold_every_permit() {
    use std::sync::{Condvar, Mutex};
    // (stage, panes parked holding a permit). Stage 0 holds a pane at its
    // first turn until it is hidden, 1 holds it from turn 2 on, 2 frees it.
    let stage = Arc::new((Mutex::new((0u8, 0u32)), Condvar::new()));
    let permits = Permits::new(2);
    let mut hidden: Vec<Pane> = (0..2)
        .map(|_| {
            let shared = new_shared(24, 80);
            feed_lines(&shared, 0..30_000);
            let stage = stage.clone();
            let cfg = Config {
                permits: permits.clone(),
                after_turn: Some(Arc::new(move |turn| {
                    let (lock, changed) = &*stage;
                    let mut at = lock.lock().expect("stage");
                    let wanted = if turn == 1 { 1 } else { 2 };
                    if turn == 2 {
                        at.1 += 1;
                        changed.notify_all();
                    }
                    while at.0 < wanted {
                        at = changed.wait(at).expect("stage");
                    }
                })),
                ..test_config()
            };
            Pane::on(shared, cfg)
        })
        .collect();
    let advance = |to: u8| {
        stage.0.lock().expect("stage").0 = to;
        stage.1.notify_all();
    };
    // A failing assert must not leave the panes blocked: dropping them joins.
    struct Release<F: Fn(u8)>(F);
    impl<F: Fn(u8)> Drop for Release<F> {
        fn drop(&mut self) {
            (self.0)(2);
        }
    }
    let _release = Release(&advance);
    for pane in &hidden {
        pane.m.set_visible(false);
    }
    advance(1);
    {
        let (lock, changed) = &*stage;
        let (_parked, timeout) = changed
            .wait_timeout_while(lock.lock().expect("stage"), Duration::from_secs(20), |s| {
                s.1 < 2
            })
            .expect("stage");
        assert!(!timeout.timed_out(), "both hidden panes park mid-catch-up");
    }
    assert_eq!(permits.held(), 2, "they hold every permit");

    let shared = new_shared(24, 80);
    feed_lines(&shared, 0..30_000);
    let mut visible = Pane::on(shared, test_config_with(&permits));
    visible.settle();
    let read = visible.m.stats().lines_read;
    assert!(read > 1_000, "it read its history: {read}");
    assert!(
        hidden.iter().all(|p| !p.m.settled()),
        "neither hidden pane has finished"
    );
    assert_copy_is_fresh(&visible);

    advance(2);
    for pane in &mut hidden {
        pane.settle();
        assert_copy_is_fresh(pane);
    }
}

#[test]
fn a_pane_without_a_permit_catches_up_once_one_frees() {
    let permits = Permits::new(1);
    let taken = permits.try_acquire().expect("a free permit");
    let shared = new_shared(24, 80);
    feed_lines(&shared, 0..30_000);
    let mut pane = Pane::on(
        shared,
        Config {
            permits: permits.clone(),
            ..test_config()
        },
    );
    // The first turn needs no permit; the chain after it does.
    wait_until("the first turn is taken", || pane.m.stats().turns >= 1);
    drop(taken);
    pane.settle();
    assert_eq!(permits.peak(), 1, "the chain held the freed permit");
    assert_eq!(permits.held(), 0);
    assert_copy_is_fresh(&pane);
}

#[test]
fn ed3_and_ris_drop_history_matches_keep_tail_matches() {
    let mut pane = Pane::new(24, 80);
    feed_lines(&pane.shared, 0..3_000);
    pane.settle();
    pane.search("needle");
    let set = pane.set();
    assert!(set.history_len() > 200 && set.tail_len() > 0);
    let tail_before = set.tail_len();
    feed(&pane.shared, "\x1b[3J");
    pane.settle();
    let set = pane.set();
    assert_eq!(set.history_len(), 0, "erased history has no matches");
    assert_eq!(set.tail_len(), tail_before, "the screen keeps its matches");
    assert_copy_is_fresh(&pane);
    feed_lines(&pane.shared, 3_000..3_400);
    pane.settle();
    assert!(pane.set().history_len() > 0, "new history is matched again");
    feed(&pane.shared, "\x1bc");
    pane.settle();
    let set = pane.set();
    assert_eq!(
        (set.history_len(), set.tail_len()),
        (0, 0),
        "RIS clears all"
    );
    assert_copy_is_fresh(&pane);
}

#[test]
fn ed3_with_no_event_drained_finds_nothing_at_once() {
    let mut pane = Pane::new(24, 80);
    feed(&pane.shared, "secret one\r\nsecret two\r\n");
    feed_lines(&pane.shared, 0..100);
    pane.settle();
    pane.search("secret");
    assert_eq!(
        pane.set().history_len(),
        2,
        "precondition: both lines found"
    );
    feed(&pane.shared, "\x1b[3J");
    // No poke and no drain between the erase and the next answer.
    pane.search("ecret");
    let set = pane.set();
    assert_eq!(
        set.history_len() + set.tail_len(),
        0,
        "deleted history is not searchable"
    );
}

#[test]
fn marks_are_the_rows_of_the_matching_lines() {
    let mut pane = Pane::new(24, 80);
    feed_lines(&pane.shared, 0..2_000);
    pane.settle();
    pane.search("needle");
    wait_until("marks are posted", || {
        pane.pump();
        pane.seen.marks.is_some()
    });
    let marks = pane.seen.marks.clone().expect("marks");
    let set = pane.set();
    assert_eq!(marks.matches, set.len());
    let lines = set.marks_input();
    let rows = pane
        .shared
        .with_terminal(LockSite::Other, |t| {
            let e = t.engine_mut();
            let snap = e.history_snapshot();
            let screen = e.screens().get(ScreenKey::Primary);
            let mem = screen
                .lines_from(e.screens().tables(), snap.sealed_end(), usize::MAX)
                .expect("tail");
            let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
            let mut out = Vec::new();
            for &raw in &lines {
                let id = LineId::ORIGIN.saturating_add(raw - LineId::ORIGIN.get());
                let next = id.saturating_add(1);
                let span = if id < snap.sealed_end() {
                    snap.rows_of_lines(80, id..next, &mut cache)
                } else {
                    mem.rows_of_lines(80, id..next, &mut cache)
                }
                .expect("rows");
                if span != tililix_engine::storage::RowSpan::PRUNED {
                    out.push(span.first_row);
                }
            }
            out
        })
        .expect("lock");
    assert_eq!(&*marks.rows, rows.as_slice());
    assert_eq!(marks.layout_generation, 80, "the pane width");
    assert!(marks.rows.windows(2).all(|w| w[0] < w[1]));
}

/// Line `n` of wide text: cells the storage-time count cannot size, so rows stay estimated until
/// the width scan has run. Every tenth line says NEEDLE.
fn wide_text(n: usize) -> String {
    let tag = if n.is_multiple_of(10) { " NEEDLE" } else { "" };
    format!(
        "Row {n} \u{4e2d}\u{6587} members {}{tag}",
        "records ".repeat(8)
    )
}

/// The row of each matching line at the pane's width, as the terminal counts them now.
fn exact_mark_rows(pane: &Pane) -> Vec<u64> {
    let lines = pane.set().marks_input();
    pane.shared
        .with_terminal(LockSite::Other, |t| {
            let e = t.engine_mut();
            let snap = e.history_snapshot();
            let screen = e.screens().get(ScreenKey::Primary);
            let mem = screen
                .lines_from(e.screens().tables(), snap.sealed_end(), usize::MAX)
                .expect("tail");
            let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
            let mut out = Vec::new();
            for &raw in &lines {
                let id = LineId::ORIGIN.saturating_add(raw - LineId::ORIGIN.get());
                let next = id.saturating_add(1);
                let span = if id < snap.sealed_end() {
                    snap.rows_of_lines(80, id..next, &mut cache)
                } else {
                    mem.rows_of_lines(80, id..next, &mut cache)
                }
                .expect("rows");
                if span != tililix_engine::storage::RowSpan::PRUNED {
                    out.push(span.first_row);
                }
            }
            out
        })
        .expect("lock")
}

/// Catches: a marks pass that ran on estimated rows and then either reruns every interval while
/// the width scan is still going (a pass per interval, forever), or never reruns once the counts
/// finish (marks left on estimates).
#[test]
fn a_marks_pass_on_estimates_waits_for_the_counts_then_reruns_once() {
    let cfg = Config {
        marks_interval: Duration::from_millis(20),
        ..test_config()
    };
    let mut pane = Pane::on(new_shared(24, 80), cfg);
    let mut chunk = String::new();
    for n in 0..40_000 {
        chunk.push_str(&wide_text(n));
        chunk.push_str("\r\n");
        if chunk.len() > 48 * 1024 {
            feed(&pane.shared, &chunk);
            chunk.clear();
        }
    }
    feed(&pane.shared, &chunk);
    pane.settle();
    // One small idle step, as the host's timer takes: the scan has begun and is far from done.
    pane.shared
        .with_terminal(LockSite::Other, |t| {
            t.maintain(MaintainBudget {
                fed_bytes: 0,
                compress_bytes: 0,
                width_scan_bytes: 64 << 10,
            })
        })
        .expect("lock");
    let counting = |p: &Pane| {
        p.shared
            .with_terminal(LockSite::Other, |t| {
                t.work_remaining().contains(WorkRemaining::WIDTHS)
            })
            .expect("lock")
    };
    assert!(
        counting(&pane),
        "the flood must leave its width scan undone"
    );
    // Not `search`: that waits for `settled`, which a pass on estimates never reaches.
    pane.m.set_needle(b"needle".to_vec());
    wait_until("the first marks are posted", || {
        pane.pump();
        pane.seen.marks_posts > 0
    });
    assert!(counting(&pane), "the first pass ran on estimates");
    // Many marks intervals go by with the scan undone: no pass may start again.
    // (The maintainer is not `settled` meanwhile: it polls for the counts.)
    std::thread::sleep(Duration::from_millis(400));
    pane.pump();
    assert_eq!(pane.seen.marks_posts, 1, "a pass per interval on estimates");

    maintain_all(&pane.shared);
    assert!(!counting(&pane));
    pane.m.poke();
    wait_until("marks are rerun on the finished counts", || {
        pane.pump();
        pane.seen.marks_posts > 1
    });
    pane.settle_quietly();
    let posts = pane.seen.marks_posts;
    let marks = pane.seen.marks.clone().expect("marks");
    assert_eq!(&*marks.rows, exact_mark_rows(&pane).as_slice());
    std::thread::sleep(Duration::from_millis(200));
    pane.pump();
    assert_eq!(pane.seen.marks_posts, posts, "the exact pass is final");
}

#[test]
fn maintainer_panic_respawns_once_then_disables() {
    let mut pane = Pane::new(24, 80);
    feed_lines(&pane.shared, 0..3_000);
    pane.settle();
    pane.search("needle");
    let want = pane.set().len();
    pane.m.send(Command::Hook(Hook::Panic));
    wait_until("the thread restarts", || pane.m.stats().panics == 1);
    pane.settle();
    assert!(!pane.m.disabled());
    assert_copy_is_fresh(&pane);
    assert_eq!(pane.set().len(), want, "the needle is answered again");
    assert_eq!(pane.seen.progress.map(|p| p.1), Some(Progress::Complete));
    pane.m.send(Command::Hook(Hook::Panic));
    wait_until("search is disabled", || pane.m.disabled());
    pane.m.set_needle(b"fox".to_vec());
    wait_until("the disabled answer", || {
        pane.pump();
        pane.seen.progress.map(|p| p.1) == Some(Progress::CannotComplete(Why::MaintainerDisabled))
    });
    assert_eq!(pane.m.stats().panics, 2);
}

/// A thread that already holds a terminal lock is refused another one (a
/// panic in debug, `None` in release). Search must end as after two panics.
#[test]
fn a_refused_lock_disables_search() {
    let leaked = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let hook_leaked = leaked.clone();
    let cfg = Config {
        // Runs on the maintainer thread: leaves its lock flag set for good.
        after_turn: Some(Arc::new(move |_| {
            if !hook_leaked.swap(true, Ordering::AcqRel) {
                std::mem::forget(tililix_pty::lock_flag::InsideTerminalLock::enter());
            }
        })),
        ..test_config()
    };
    let mut pane = Pane::on(new_shared(24, 80), cfg);
    feed_lines(&pane.shared, 0..100);
    pane.settle();
    feed_lines(&pane.shared, 100..200);
    pane.m.poke();
    wait_until("search is disabled", || pane.m.disabled());
    pane.m.set_needle(b"fox".to_vec());
    wait_until("the disabled answer", || {
        pane.pump();
        pane.seen.progress.map(|p| p.1) == Some(Progress::CannotComplete(Why::MaintainerDisabled))
    });
}

#[test]
fn zstd_decode_error_rereads_once_then_gives_up() {
    let mut pane = Pane::new(24, 80);
    feed_lines(&pane.shared, 0..20_000);
    pane.settle();
    let corrupt = |pane: &Pane, i: usize| {
        let (tx, rx) = mpsc::channel();
        pane.m.send(Command::Hook(Hook::CorruptChunk(i, tx)));
        assert!(
            rx.recv_timeout(Duration::from_secs(20)).expect("reply"),
            "chunk {i} is packed"
        );
    };
    assert!(pane.dump().chunks > 8);
    let f = fresh(&pane.shared);
    let want = brute_force(&f.history, &f.tail, f.first_line, f.end_line, b"needle");

    corrupt(&pane, 3);
    pane.search("needle");
    assert_eq!(pane.m.stats().rereads, 1, "re-read once");
    assert_eq!(
        pane.set().len(),
        want,
        "nothing is missing after the re-read"
    );
    assert_eq!(pane.seen.progress.map(|p| p.1), Some(Progress::Complete));
    assert_copy_is_fresh(&pane);

    corrupt(&pane, 3);
    pane.m.set_needle(b"needle ".to_vec());
    pane.settle_quietly();
    assert_eq!(pane.m.stats().rereads, 1, "no second re-read");
    assert_eq!(
        pane.seen.progress.map(|p| p.1),
        Some(Progress::CannotComplete(Why::ChunkGivenUp))
    );
    assert!(
        pane.set().len() < want,
        "the given-up chunk is not searched"
    );
}

#[test]
fn pruned_history_drops_old_chunks_and_their_matches() {
    let shared = shared_keeping(24, 80, 3_000);
    feed_lines(&shared, 0..2_000);
    let mut pane = Pane::on(shared, test_config());
    pane.settle();
    pane.search("needle");
    for from in (2_000..14_000).step_by(2_000) {
        feed_lines(&pane.shared, from..from + 2_000);
        pane.settle();
    }
    assert_copy_is_fresh(&pane);
    let f = fresh(&pane.shared);
    let dump = pane.dump();
    assert!(dump.coverage.newest.start > BASE + 1_000, "old chunks went");
    assert_eq!(
        pane.set().history_len() + pane.set().tail_len(),
        brute_force(&f.history, &f.tail, f.first_line, f.end_line, b"needle"),
        "matches on pruned lines went with them"
    );
}

#[test]
fn the_ceiling_stops_the_fill_and_the_counter_says_so() {
    let shared = new_shared(24, 80);
    feed_lines(&shared, 0..60_000);
    let cfg = Config {
        ceiling_bytes: Some(150_000),
        ..test_config()
    };
    let mut pane = Pane::on(shared, cfg);
    pane.settle();
    let stats = pane.m.stats();
    assert!(
        stats.copy_bytes <= 150_000 + 70_000,
        "copy bytes {}",
        stats.copy_bytes
    );
    let dump = pane.dump();
    assert!(
        dump.coverage.newest.start > BASE + 20_000,
        "older text was left"
    );
    pane.search("needle");
    assert_eq!(
        pane.seen.progress.map(|p| p.1),
        Some(Progress::CannotComplete(Why::CeilingStopped))
    );
    assert!(!pane.set().is_empty());
    assert!(!pane.set().complete());
    // The newest text is intact and new output is still matched.
    feed_lines(&pane.shared, 60_000..60_200);
    pane.settle();
    let after = pane.dump();
    assert_eq!(after.coverage.newest.end, fresh(&pane.shared).end_line);
    assert!(after.coverage.newest.start >= dump.coverage.newest.start);
}

/// A line of `len` bytes whose every 8 bytes differ from their neighbours:
/// lost or repeated text shows as a different copy.
fn counting_line(len: usize) -> String {
    let mut line = String::with_capacity(len + 8);
    let mut i = 0u32;
    while line.len() < len {
        line.push_str(&format!("{i:07} "));
        i += 1;
    }
    line.truncate(len - 1);
    line.push('x'); // the terminal trims trailing spaces
    line
}

/// Reads a 2 MB line over many turns while a resize lands between two of
/// them, then checks the copy equals a fresh read.
fn long_line_survives_a_resize_between_turns(eager: bool) {
    const LEN: usize = 2_000_000;
    let shared = new_shared(24, 80);
    feed(&shared, "short one\r\n");
    let line = counting_line(LEN);
    for piece in line.as_bytes().chunks(64 * 1024) {
        feed(&shared, std::str::from_utf8(piece).expect("ascii"));
    }
    feed(&shared, "\r\nafter\r\n");
    feed_lines(&shared, 0..100);
    let on_thread = shared.clone();
    let cfg = Config {
        after_turn: Some(Arc::new(move |turn| {
            if turn == 3 {
                resize(&on_thread, 24, 120);
            } else if turn > 3 && !eager {
                on_thread
                    .with_terminal(LockSite::Other, |t| {
                        let _ = t.maintain(MaintainBudget::IDLE);
                    })
                    .expect("lock");
            }
        })),
        ..test_config()
    };
    let mut pane = Pane::on(shared, cfg);
    pane.settle();
    assert!(pane.m.stats().turns > 6, "the line was read in a few turns");
    // Idle maintenance may still be pending: finish it, then compare.
    maintain_all(&pane.shared);
    pane.settle();
    assert_copy_is_fresh(&pane);
    let want = format!("short one\n{line}\n").to_ascii_lowercase();
    let got = pane.dump().text;
    assert!(
        got.starts_with(want.as_bytes()),
        "the long line is intact after the resize"
    );
    // The engine's pieces of the line follow it as empty lines, so ids stay consecutive.
    let rest = got[want.len()..].trim_ascii_start();
    assert!(rest.starts_with(b"after\n"), "the line after it follows");
}

#[test]
fn a_long_line_read_across_turns_survives_an_eager_resize() {
    long_line_survives_a_resize_between_turns(true);
}

#[test]
fn a_long_line_read_across_turns_survives_a_lazy_resize_and_reflow_steps() {
    long_line_survives_a_resize_between_turns(false);
}

#[test]
fn a_growing_unfinished_line_is_not_read_again_every_turn() {
    const CHUNK: usize = 16 * 1024;
    let mut pane = Pane::new(24, 80);
    feed_lines(&pane.shared, 0..300);
    pane.settle();
    let before = pane.m.stats().tail_bytes_read;
    // A line that grows to 640 KB (8,000 rows) one feed at a time.
    for i in 0..40 {
        let piece: String = (0..CHUNK)
            .map(|j| (b'a' + ((i * 7 + j) % 23) as u8) as char)
            .collect();
        feed(&pane.shared, &piece);
        pane.settle();
    }
    let read = pane.m.stats().tail_bytes_read - before;
    // Past 512 rows (40 KB) the line is left out until it ends.
    assert!(read < 512 * 1024, "the tail's reads wrote {read} bytes");
    feed(&pane.shared, "NEEDLE\r\n");
    feed_lines(&pane.shared, 300..400);
    pane.settle();
    assert_copy_is_fresh(&pane);
    pane.search("needle");
    assert!(pane.set().len() >= 10, "the ended line is found");
}

/// `n` lines of pseudo-random hex (they compress poorly), 64 bytes each.
fn noise_lines(seed: &mut u64, n: usize) -> String {
    let mut out = String::new();
    for _ in 0..n {
        for _ in 0..4 {
            *seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            out.push_str(&format!("{:016x}", *seed));
        }
        out.push_str("\r\n");
    }
    out
}

#[test]
fn a_line_past_the_byte_cap_makes_the_search_incomplete() {
    let cfg = Config {
        max_line_bytes: 100_000,
        ..test_config()
    };
    let mut pane = Pane::on(new_shared(24, 80), cfg);
    feed_lines(&pane.shared, 0..50);
    pane.search("needle");
    assert_eq!(pane.seen.progress.map(|p| p.1), Some(Progress::Complete));
    // Longer than the cap and than one read slice: the cap acts between slices.
    let long = format!("HEAD NEEDLE {} TAIL NEEDLE\r\n", "x".repeat(400_000));
    feed(&pane.shared, &long);
    // Far enough that the line leaves the live tail and is read into history.
    feed_lines(&pane.shared, 50..6_000);
    pane.settle();
    assert_eq!(
        pane.seen.progress.map(|p| p.1),
        Some(Progress::CannotComplete(Why::LineCut)),
        "the dropped rest of the line is not silent"
    );
}

#[test]
fn output_that_pushes_old_text_past_the_ceiling_makes_the_search_incomplete() {
    let cfg = Config {
        ceiling_bytes: Some(200_000),
        ..test_config()
    };
    let mut pane = Pane::on(new_shared(24, 80), cfg);
    let mut seed = 7;
    feed(&pane.shared, "ANCIENTMARK one\r\nANCIENTMARK two\r\n");
    // 3 MB of output, a chunk at a time: the copy follows it and evicts.
    for _ in 0..30 {
        feed(&pane.shared, &noise_lines(&mut seed, 1_500));
        pane.settle();
    }
    let dump = pane.dump();
    assert!(
        dump.coverage.newest.start > BASE + 2,
        "the old text was evicted"
    );
    pane.search("ancientmark");
    assert_eq!(
        pane.seen.progress.map(|p| p.1),
        Some(Progress::CannotComplete(Why::CeilingStopped)),
        "text that left the copy cannot be searched"
    );
    assert!(!pane.set().complete());
}

#[test]
fn the_backward_fill_never_buffers_a_block_of_huge_lines() {
    const LINES: usize = 50;
    const LEN: usize = 320 * 1024;
    let shared = new_shared(24, 10_000);
    let mut seed = 11;
    for n in 0..LINES {
        // 320 KB lines: the 32 lines a block holds at least would be 10 MB.
        let mut line = format!("line {n} ");
        while line.len() < LEN {
            line.push_str(&noise_lines(&mut seed, 1)[..64]);
        }
        feed(&shared, &line);
        feed(&shared, "\r\n");
    }
    let cfg = Config {
        ceiling_bytes: Some(64 << 20),
        ..test_config()
    };
    let mut pane = Pane::on(shared, cfg);
    pane.settle();
    let peak = pane.m.stats().fill_block_peak;
    assert!(peak <= 5 << 20, "a fill block held {peak} bytes");
    assert_copy_is_fresh(&pane);
}

#[test]
fn a_five_megabyte_line_is_kept_whole_and_found_once_at_the_right_byte() {
    const LEN: usize = 5 * 1024 * 1024;
    // Offsets near the end, across the 512 KiB cut, and across two read
    // pieces (a slice ends on a row boundary, every 80 bytes).
    let offsets = [98_236usize, 196_476, 524_284, LEN - 100, LEN - 8];
    let mut line: Vec<u8> = (0..LEN).map(|i| b'a' + (i % 5) as u8).collect();
    for at in offsets {
        line[at..at + 8].copy_from_slice(b"zqxjzqxj");
    }
    let mut pane = Pane::new(24, 80);
    feed(&pane.shared, "short one\r\nshort two\r\nshort three\r\n");
    for piece in line.chunks(256 * 1024) {
        feed(&pane.shared, std::str::from_utf8(piece).expect("ascii"));
    }
    feed(&pane.shared, "\r\nafter\r\n");
    feed_lines(&pane.shared, 0..200);
    pane.settle();
    assert_copy_is_fresh(&pane);
    pane.search("zqxjzqxj");
    let first = fresh(&pane.shared).first_line;
    let set = pane.set();
    let keys: Vec<(u64, u32)> = (0..set.len())
        .map(|i| {
            let k = set.get(i).expect("key");
            (k.line - first, k.byte)
        })
        .collect();
    let want: Vec<(u64, u32)> = offsets.iter().map(|&o| (3, o as u32)).collect();
    assert_eq!(keys, want, "each needle once, at its line and byte");
    assert!(set.complete());
}

/// A needle set while the copy has not read the terminal's latest output is
/// still building, however complete the copy's own lines look; once the turn
/// runs, the answer follows with what it found.
#[test]
fn a_search_over_an_unread_terminal_is_building_until_it_reads() {
    let cfg = Config {
        hidden_period: Duration::from_secs(3600),
        ..test_config()
    };
    let mut pane = Pane::on(new_shared(24, 80), cfg);
    pane.settle();
    // Hidden: the next poke's turn waits out the (very long) period.
    pane.m.set_visible(false);
    feed_lines(&pane.shared, 0..300);
    pane.m.poke();
    let generation = pane.m.set_needle(b"needle".to_vec());
    let first = loop {
        match pane
            .rx
            .recv_timeout(Duration::from_secs(20))
            .expect("an event")
        {
            Event::Matches(u) if u.generation == generation => break u,
            Event::Progress(p) if p.generation == generation => {
                assert!(
                    p.state
                        == Progress::Building {
                            scanned: 0,
                            backlog: 0,
                        },
                    "behind the terminal: {p:?}"
                );
            }
            _ => {}
        }
    };
    assert!(
        !first.matches.complete(),
        "an unread terminal is not searched"
    );
    pane.m.set_visible(true);
    pane.m.poke();
    pane.settle_quietly();
    assert_eq!(pane.set().len(), 30, "found once it read");
    assert!(pane.set().complete());
    assert_eq!(pane.seen.progress.map(|p| p.1), Some(Progress::Complete));
}

/// The progress tracks the backlog the needle found: output that keeps coming
/// while the search runs is scanned as it arrives and never holds the
/// progress at "building" once that backlog is done.
#[test]
fn a_search_under_continuous_output_completes_and_stays_complete() {
    let mut pane = Pane::new(24, 80);
    pane.settle();
    feed_lines(&pane.shared, 0..2_000);
    pane.settle();
    let generation = pane.m.set_needle(b"needle".to_vec());
    let mut next = 2_000;
    let mut states = Vec::new();
    let mut tail_pokes = 0;
    let deadline = Instant::now() + Duration::from_secs(20);
    while tail_pokes < 100 {
        assert!(Instant::now() < deadline, "never completed: {states:?}");
        // Paced to the maintainer, so a loaded machine never opens a gap.
        wait_until("the maintainer caught up", || pane.m.settled());
        feed_lines(&pane.shared, next..next + 20);
        next += 20;
        pane.m.poke();
        for event in pane.rx.try_iter() {
            if let Event::Progress(p) = event {
                if p.generation == generation {
                    states.push(p.state);
                }
            }
        }
        if states.contains(&Progress::Complete) {
            tail_pokes += 1;
        }
    }
    let first = states
        .iter()
        .position(|s| *s == Progress::Complete)
        .expect("complete");
    assert!(
        states[first..].iter().all(|s| *s == Progress::Complete),
        "building again after complete: {states:?}"
    );
}

/// Output that scrolls a match off the screen while the copy is held back
/// (the parse thread wants the lock, so a turn reads the screen but no
/// history) leaves that match on lines the set calls unread, never just
/// missing: the card would drop a selection on it for good.
#[test]
fn a_match_scrolled_off_before_the_copy_reads_it_stays_unread_not_gone() {
    let mut pane = Pane::new(24, 80);
    let lines: String = (0..200)
        .map(|i| {
            if i % 10 == 0 {
                format!("line {i} needle\r\n")
            } else {
                format!("line {i}\r\n")
            }
        })
        .collect();
    feed(&pane.shared, &lines);
    pane.settle();
    pane.search("needle");
    let set = pane.set();
    let newest = set.get(set.len() - 1).expect("a match");
    // A feeder racing the maintainer for the lock as the parse thread does:
    // while it waits, a turn that has read the screen reads no history.
    let shared = pane.shared.clone();
    let feeder = std::thread::spawn(move || {
        // 2,000 more matches over 20,000 lines: under the history cap, so
        // none is dropped as too old.
        for chunk in 0..2_000 {
            let text: String = (0..10)
                .map(|i| {
                    let n = 200 + chunk * 10 + i;
                    if i == 0 {
                        format!("more {n} needle\r\n")
                    } else {
                        format!("more {n}\r\n")
                    }
                })
                .collect();
            let mut guard = shared.lock_as_feeder().expect("lock");
            guard.feed(text.as_bytes());
            guard.note_fed(text.len());
            guard.release();
        }
    });
    let mut posts = 0;
    let mut last = None;
    let mut check = |pane: &mut Pane| {
        for event in pane.rx.try_iter() {
            if let Event::Matches(u) = event {
                posts += 1;
                let set = &u.matches;
                assert!(
                    set.index_of(newest).is_some() || set.is_unread(newest.line),
                    "post {posts}: the match vanished; {} matches",
                    set.len()
                );
                last = Some(u.matches.clone());
            }
        }
    };
    while !feeder.is_finished() {
        pane.m.poke();
        check(&mut pane);
    }
    feeder.join().expect("the feeder");
    pane.m.poke();
    // Not `settle`: it would take the posts this test checks.
    wait_until("the maintainer settles", || pane.m.settled());
    check(&mut pane);
    let last = last.expect("a set posted during the output");
    assert!(last.index_of(newest).is_some(), "read in the end");
}

/// `seq 1 n` as a terminal sees it.
fn seq_lines(range: std::ops::Range<u64>) -> String {
    range.map(|n| format!("{n}\r\n")).collect()
}

/// The user's case: a flood (`seq`) big enough to open a gap, searched while
/// it runs or after it ended, ends complete.
#[test]
fn a_search_over_a_seq_flood_completes() {
    for during in [false, true] {
        let mut pane = Pane::new(24, 80);
        pane.settle();
        let mut generation = 0;
        let mut states = Vec::new();
        let mut found = 0;
        let mut collect = |pane: &mut Pane, generation: u64| {
            for event in pane.rx.try_iter() {
                match event {
                    Event::Progress(p) if p.generation == generation => states.push(p.state),
                    Event::Matches(u) if u.generation == generation => found = u.matches.len(),
                    _ => {}
                }
            }
        };
        // Debug builds feed a fifth: still far past what opens a gap.
        let total = if cfg!(debug_assertions) {
            1_000_001u64
        } else {
            5_000_001u64
        };
        let step = 100_000u64;
        for from in (1..total).step_by(step as usize) {
            feed(&pane.shared, &seq_lines(from..from + step));
            pane.m.poke();
            if during && from == 1 + 2 * step {
                generation = pane.m.set_needle(b"424242".to_vec());
            }
            collect(&mut pane, generation);
        }
        if !during {
            wait_until("the maintainer settles", || pane.m.settled());
            generation = pane.m.set_needle(b"424242".to_vec());
        }
        wait_until("the maintainer settles", || pane.m.settled());
        collect(&mut pane, generation);
        let last = states.last().copied();
        let tail: Vec<_> = states.iter().rev().take(4).collect();
        assert_eq!(last, Some(Progress::Complete), "during={during}: {tail:?}");
        let want = (1..total)
            .map(|n| {
                let digits = n.to_string();
                digits
                    .as_bytes()
                    .windows(6)
                    .filter(|w| *w == b"424242")
                    .count()
            })
            .sum::<usize>();
        assert_eq!(found, want, "during={during}");
    }
}

/// A flood that outruns the history limit prunes lines the search never
/// scanned; they must leave its backlog, or it never completes and no marks
/// are posted.
#[test]
fn marks_arrive_after_a_flood_pruned_unscanned_lines() {
    let shared = shared_keeping(24, 80, 50_000);
    let mut pane = Pane::on(shared, test_config());
    for from in (1..1_000_001u64).step_by(100_000) {
        feed(&pane.shared, &seq_lines(from..from + 100_000));
        pane.m.poke();
        if from == 200_001 {
            pane.m.set_needle(b"4242".to_vec());
        }
    }
    pane.settle_quietly();
    wait_until("marks are posted", || {
        pane.pump();
        pane.seen.marks.is_some()
    });
    assert_eq!(pane.seen.progress.map(|p| p.1), Some(Progress::Complete));
    let marks = pane.seen.marks.clone().expect("marks");
    assert_eq!(marks.matches, pane.set().len());
    assert!(!marks.rows.is_empty());
}

#[test]
fn a_set_capped_at_the_history_limit_says_so() {
    let mut pane = Pane::new(24, 80);
    feed(&pane.shared, &"needle\r\n".repeat(12_000));
    pane.settle();
    pane.search("needle");
    let set = pane.set();
    assert_eq!(set.history_len(), tililix_core::search::HISTORY_CAP);
    assert!(set.capped(), "the counter shows a plus past the cap");
}

/// A two-line shell prompt that can redraw itself (OSC 133): the cursor stays
/// on "input" until a mark says "output", as under a program that sends none.
const PROMPT: &str = "\x1b]133;A;redraw=1\x07~/src main\r\n$ \x1b]133;B\x07";

/// A resize that clears a prompt the shell redraws is the only source of a
/// rewrite edit. Here the prompt is the oldest line and the program under it
/// never marked its output, so the edit covers the whole history, among it the
/// lines the backward fill has read but not stored yet.
#[test]
fn an_edit_over_lines_the_fill_has_buffered_reaches_the_copy() {
    let shared = new_shared(24, 80);
    feed(&shared, &format!("{PROMPT}typing\r\n"));
    feed_lines(&shared, 0..30_000);
    // Blank rows under the cursor, so that the resize drops one of them
    // instead of pushing a line into history: the line ids stay where they are.
    feed(&shared, "\x1b[3;1H\x1b[J");
    compress_all(&shared);
    let on_thread = shared.clone();
    let cfg = Config {
        turn_budget: Duration::from_secs(3600),
        after_turn: Some(Arc::new(move |turn| {
            if turn == 3 {
                resize(&on_thread, 23, 80);
            }
        })),
        ..test_config()
    };
    let mut pane = Pane::on(shared, cfg);
    pane.settle();
    assert!(
        pane.m.stats().cut_backs > 0,
        "the resize rewrote the prompt's lines"
    );
    assert!(
        pane.m.stats().turns > 3,
        "the edit came while the fill was at work"
    );
    assert_copy_is_fresh(&pane);
}

/// A prompt at the top of a long history, rewritten by a resize, under an
/// edit cap of `max_edit_bytes`; the pane after it settled.
fn pane_after_a_history_wide_edit(max_edit_bytes: usize) -> Pane {
    let shared = new_shared(24, 80);
    feed(&shared, &format!("{PROMPT}typing\r\n"));
    feed_lines(&shared, 0..5_000);
    feed(&shared, "\x1b[3;1H\x1b[J");
    let cfg = Config {
        max_edit_bytes,
        ..test_config()
    };
    let mut pane = Pane::on(shared, cfg);
    pane.settle();
    assert_eq!(pane.m.stats().clears, 0, "the first read is no rebuild");
    resize(&pane.shared, 23, 80);
    pane.search("needle");
    pane
}

/// The set holds as many matches as a fresh read of the terminal finds.
fn assert_matches_are_fresh(pane: &Pane) {
    let f = fresh(&pane.shared);
    let want = brute_force(&f.history, &f.tail, f.first_line, f.end_line, b"needle");
    assert_eq!(pane.set().len(), want);
}

#[test]
fn a_thaw_cuts_the_copy_back_and_the_new_text_is_found() {
    let pane = pane_after_a_history_wide_edit(4096);
    assert!(
        pane.m.stats().cut_backs > 0,
        "the rewrite cut the copy back"
    );
    assert_eq!(pane.m.stats().clears, 0, "cut back, not rebuilt");
    assert_copy_is_fresh(&pane);
    assert_matches_are_fresh(&pane);
}

#[test]
fn a_cut_back_needs_no_byte_cap_on_the_text_it_rereads() {
    let pane = pane_after_a_history_wide_edit(usize::MAX);
    assert_eq!(pane.m.stats().clears, 0, "cut back, not rebuilt");
    assert_copy_is_fresh(&pane);
    assert_matches_are_fresh(&pane);
}

/// Resizes, as a window does, then plays the shell: it draws its prompt
/// again from the top of the active area.
fn resize_and_redraw(pane: &mut Pane, rows: usize, cols: usize) {
    resize(&pane.shared, rows, cols);
    feed(
        &pane.shared,
        &format!("\x1b[{}A\r\x1b[J{PROMPT}redrawn", rows - 1),
    );
    pane.settle();
}

#[test]
fn prompt_redraws_after_resizes_leave_the_copy_fresh() {
    let mut pane = Pane::new(8, 40);
    feed_lines(&pane.shared, 0..3_000);
    // A two-line prompt, the command line of five rows at this width.
    feed(&pane.shared, &format!("{PROMPT}{}", "x".repeat(190)));
    pane.settle();
    assert_copy_is_fresh(&pane);
    let cut_backs = |pane: &Pane| pane.m.stats().cut_backs;
    assert_eq!(cut_backs(&pane), 0, "no rewrite yet");

    // Fewer rows: the prompt now starts above the active area, and the
    // terminal clears it. The thaw cuts the copy back to the prompt's line.
    resize_and_redraw(&mut pane, 4, 40);
    assert_eq!(cut_backs(&pane), 1, "the resize rewrote history lines");
    assert_eq!(
        pane.m.stats().clears,
        0,
        "the copy was cut back, not rebuilt"
    );
    assert_copy_is_fresh(&pane);

    // A new width reflows the lines the redrawn prompt sits among.
    resize_and_redraw(&mut pane, 4, 20);
    assert_copy_is_fresh(&pane);
}

#[test]
fn a_history_turn_holds_no_pane_lock() {
    let mut pane = Pane::new(24, 80);
    feed_lines(&pane.shared, 0..20_000);
    pane.settle();
    let shared = pane.shared.clone();
    let (held_tx, held_rx) = mpsc::channel();
    let holder = std::thread::spawn(move || {
        let guard = shared.lock().expect("lock");
        held_tx.send(()).expect("held");
        std::thread::sleep(Duration::from_millis(500));
        guard.release();
    });
    held_rx.recv().expect("the lock is held");
    let generation = pane.m.set_needle(b"row".to_vec());
    let started = Instant::now();
    let mut found = 0;
    // Bounded by its own deadline, not by a condition that may never hold.
    while started.elapsed() < Duration::from_millis(400) && found < 1_000 {
        for event in pane.rx.try_iter() {
            if let Event::Matches(u) = event {
                if u.generation == generation {
                    found = u.matches.len();
                }
            }
        }
        std::thread::yield_now();
    }
    holder.join().expect("holder");
    assert!(
        found >= 1_000,
        "sealed lines are scanned while someone else holds the pane lock ({found})"
    );
}

#[test]
fn the_ids_after_a_cut_line_stay_consecutive() {
    let mut pane = Pane::new(24, 80);
    feed_lines(&pane.shared, 0..500);
    feed(
        &pane.shared,
        &format!("{} needle\r\n", counting_line(3_000_000)),
    );
    feed_lines(&pane.shared, 500..1_500);
    pane.settle();
    assert_copy_is_fresh(&pane);
    pane.search("needle");
    assert_matches_are_fresh(&pane);
    let last = {
        let set = pane.set();
        set.get(set.len() - 1).expect("a match").line
    };
    assert!(
        last > fresh(&pane.shared).end_line - 1_500,
        "the newest match sits on its own line after the cut one"
    );
}

#[test]
fn a_line_cut_by_the_size_limit_is_searched_as_one_line() {
    let mut pane = Pane::new(24, 80);
    let line = format!(
        "{} needle {}",
        counting_line(2_500_000),
        counting_line(100_000)
    );
    feed(&pane.shared, "short\r\n");
    for piece in line.as_bytes().chunks(64 * 1024) {
        feed(&pane.shared, std::str::from_utf8(piece).expect("ascii"));
    }
    feed(&pane.shared, "\r\n");
    // The line leaves the live screen, so it is stored history.
    feed_lines(&pane.shared, 1..60);
    pane.settle();
    pane.search("needle");
    let set = pane.set();
    let long: Vec<_> = (0..set.len())
        .filter_map(|i| set.get(i))
        .filter(|k| k.byte > 1_000)
        .collect();
    assert_eq!(long.len(), 1, "once, across the pieces");
    assert_eq!(long[0].byte, 2_500_001, "at its place in the joined line");
}

#[test]
fn a_pruned_head_of_a_long_line_leaves_its_rest_as_one_line() {
    let shared = shared_keeping(24, 80, 5_000);
    let mut pane = Pane::on(shared, test_config());
    feed(&pane.shared, "head\r\n");
    let line = counting_line(1_500_000);
    for piece in line.as_bytes().chunks(64 * 1024) {
        feed(&pane.shared, std::str::from_utf8(piece).expect("ascii"));
    }
    feed(&pane.shared, " needle\r\n");
    feed_lines(&pane.shared, 0..8_000);
    pane.settle();
    assert_copy_is_fresh(&pane);
    pane.search("needle");
    assert_matches_are_fresh(&pane);
}

#[test]
fn output_during_a_fill_is_found_once_not_twice() {
    let mut pane = Pane::new(24, 80);
    feed_lines(&pane.shared, 0..30_000);
    pane.m.poke();
    pane.m.set_needle(b"needle".to_vec());
    for from in (30_000..36_000).step_by(1_000) {
        feed_lines(&pane.shared, from..from + 1_000);
        pane.m.poke();
    }
    pane.settle_quietly();
    pane.settle();
    assert_matches_are_fresh(&pane);
    assert_eq!(pane.seen.progress.map(|p| p.1), Some(Progress::Complete));
}

#[test]
fn the_tail_is_read_in_one_bounded_turn() {
    let mut pane = Pane::new(24, 80);
    pane.settle();
    let kib = "k".repeat(1_000);
    let mut out = String::new();
    for n in 0..10_000 {
        out.push_str(&format!("{n} {kib}\r\n"));
        if out.len() > 512 * 1024 {
            feed(&pane.shared, &out);
            out.clear();
        }
    }
    feed(&pane.shared, &out);
    pane.settle();
    let budget = tililix_core::search::schedule::WORKER_TURN_BUDGET.as_micros() as u64;
    let longest = pane.m.stats().longest_turn_cpu_us;
    assert!(
        longest <= budget * 4,
        "a turn used {longest} us of CPU holding the lock, budget {budget}"
    );
}

#[test]
fn ed3_between_a_scan_step_and_its_answer_drops_the_answer() {
    let shared = new_shared(24, 80);
    feed(&shared, "secret one\r\nsecret two\r\n");
    feed_lines(&shared, 0..100);
    let armed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (hook_shared, hook_armed) = (shared.clone(), armed.clone());
    let cfg = Config {
        after_step: Some(Arc::new(move |_| {
            if hook_armed.swap(false, Ordering::SeqCst) {
                feed(&hook_shared, "\x1b[3J");
            }
        })),
        ..test_config()
    };
    let mut pane = Pane::on(shared, cfg);
    pane.settle();
    pane.search("secret");
    assert_eq!(pane.set().len(), 2);
    armed.store(true, Ordering::SeqCst);
    let generation = pane.m.set_needle(b"ecret".to_vec());
    pane.settle_quietly();
    let answers: Vec<usize> = pane
        .rx
        .try_iter()
        .filter_map(|e| match e {
            Event::Matches(u) if u.generation == generation => Some(u.matches.len()),
            _ => None,
        })
        .collect();
    assert!(
        answers.iter().all(|&n| n == 0),
        "erased history is never answered: {answers:?}"
    );
    assert_eq!(pane.set().len(), 0);
}

/// Rows the matching `lines` have at `width`, from the engine's own row counts.
fn expected_rows(shared: &TerminalShared, lines: &[u64], width: u16) -> Vec<u64> {
    shared
        .with_terminal(LockSite::Other, |t| {
            let e = t.engine_mut();
            let snap = e.history_snapshot();
            let screen = e.screens().get(ScreenKey::Primary);
            let mem = screen
                .lines_from(e.screens().tables(), snap.sealed_end(), usize::MAX)
                .expect("tail");
            let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
            let mut out = Vec::new();
            for &raw in lines {
                let id = LineId::ORIGIN.saturating_add(raw - LineId::ORIGIN.get());
                let next = id.saturating_add(1);
                let span = if id < snap.sealed_end() {
                    snap.rows_of_lines(width, id..next, &mut cache)
                } else {
                    mem.rows_of_lines(width, id..next, &mut cache)
                }
                .expect("rows");
                if span != tililix_engine::storage::RowSpan::PRUNED {
                    out.push(span.first_row);
                }
            }
            out
        })
        .expect("lock")
}

#[test]
fn marks_follow_a_width_change_without_a_stale_row() {
    let mut pane = Pane::new(24, 80);
    feed_lines(&pane.shared, 0..3_000);
    pane.settle();
    pane.search("needle");
    resize(&pane.shared, 24, 50);
    pane.settle();
    pane.search("needle");
    wait_until("marks at the new width", || {
        pane.pump();
        pane.seen
            .marks
            .as_ref()
            .is_some_and(|m| m.layout_generation == 50)
    });
    let marks = pane.seen.marks.clone().expect("marks");
    let lines = pane.set().marks_input();
    assert_eq!(
        &*marks.rows,
        expected_rows(&pane.shared, &lines, 50).as_slice()
    );
}

#[test]
fn marks_for_unsealed_lines_equal_a_frame_walk() {
    let mut pane = Pane::new(24, 80);
    pane.settle();
    // Fed after the last idle maintenance: the newest lines are unsealed.
    feed_lines(&pane.shared, 0..300);
    pane.search("needle");
    wait_until("marks are posted", || {
        pane.pump();
        pane.seen.marks.is_some()
    });
    let marks = pane.seen.marks.clone().expect("marks");
    let lines = pane.set().marks_input();
    assert_eq!(
        &*marks.rows,
        expected_rows(&pane.shared, &lines, 80).as_slice()
    );
}

#[test]
fn marks_from_before_a_prune_are_hidden_until_the_next_update() {
    let shared = shared_keeping(24, 80, 3_000);
    feed_lines(&shared, 0..2_000);
    let mut pane = Pane::on(shared, test_config());
    pane.settle();
    pane.search("needle");
    for from in (2_000..10_000).step_by(2_000) {
        feed_lines(&pane.shared, from..from + 2_000);
        pane.settle();
    }
    wait_until("marks are posted", || {
        pane.pump();
        pane.seen.marks.is_some()
    });
    let first = fresh(&pane.shared).first_line;
    let base = pane.seen.marks.as_ref().expect("marks").base;
    assert!(
        base <= first && first - base < 4_000,
        "base {base} first {first}"
    );
}

#[test]
fn an_alternate_screen_line_wrapped_over_three_rows_is_named_by_its_first_row_and_keeps_its_joined_bytes(
) {
    let mut pane = Pane::new(24, 80);
    pane.settle();
    let text = format!("{}needle{}", "a".repeat(78), "b".repeat(116));
    feed(&pane.shared, &format!("\x1b[?1049h\x1b[2J\x1b[1;1H{text}"));
    pane.search("needle");
    let seen = pane.seen.matches.clone().expect("m");
    assert_eq!(seen.screen, ScreenKey::Alternate);
    let keys: Vec<_> = (0..seen.matches.len())
        .filter_map(|i| seen.matches.get(i))
        .map(|k| (k.line, k.byte))
        .collect();
    assert_eq!(keys, vec![(0, 78)]);
}

#[test]
fn a_line_over_four_mib_inside_a_flood_gap_is_still_searchable() {
    let shared = new_shared(24, 80);
    feed_lines(&shared, 0..2_000);
    let line = format!("{} needle", counting_line(5 * 1024 * 1024));
    for piece in line.as_bytes().chunks(256 * 1024) {
        feed(&shared, std::str::from_utf8(piece).expect("ascii"));
    }
    feed(&shared, "\r\n");
    // More output than the first read takes: the older part is filled backward afterwards.
    feed_lines(&shared, 2_000..60_000);
    let mut pane = Pane::on(shared, test_config());
    pane.settle();
    pane.search("needle");
    assert_copy_is_fresh(&pane);
    assert_matches_are_fresh(&pane);
    assert_eq!(pane.seen.progress.map(|p| p.1), Some(Progress::Complete));
}

#[test]
fn an_unterminated_line_over_one_mib_stops_scheduling_turns() {
    let mut pane = Pane::new(24, 80);
    pane.settle();
    let line = counting_line(1_500_000);
    for piece in line.as_bytes().chunks(64 * 1024) {
        feed(&pane.shared, std::str::from_utf8(piece).expect("ascii"));
    }
    pane.settle();
    let turns = pane.m.stats().turns;
    // One pause, not a wait on a condition: a busy loop would add turns meanwhile.
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(pane.m.stats().turns, turns, "idle turns on an open line");
}

#[test]
fn a_piece_boundary_at_the_flood_start_settles_without_repeated_clears() {
    let limits = tililix_core::search::sync::Limits::for_cols(80);
    for j in (0..24).step_by(3) {
        let shared = new_shared(24, 80);
        feed_lines(
            &shared,
            0..usize::try_from(limits.gap_lines).expect("lines") + 100,
        );
        let line = format!("{} needle", counting_line(3 * 1024 * 1024));
        for piece in line.as_bytes().chunks(256 * 1024) {
            feed(&shared, std::str::from_utf8(piece).expect("ascii"));
        }
        feed(&shared, "\r\n");
        // The newest part starts `recent` lines before the end: j lines into the pieces' tail.
        feed_lines(
            &shared,
            0..usize::try_from(limits.recent).expect("lines") - j,
        );
        let mut pane = Pane::on(shared, test_config());
        pane.settle();
        pane.search("needle");
        assert!(
            pane.m.stats().clears <= 1,
            "j={j}: {} clears",
            pane.m.stats().clears
        );
        assert_copy_is_fresh(&pane);
        assert_matches_are_fresh(&pane);
    }
}

#[test]
fn turns_during_a_flood_come_at_a_low_fixed_rate() {
    let mut pane = Pane::new(24, 80);
    pane.settle();
    let turns = pane.m.stats().turns;
    let started = Instant::now();
    // Many small feeds, each poked, as a parse thread under a flood does.
    let mut n = 0;
    while started.elapsed() < Duration::from_millis(600) {
        feed_lines(&pane.shared, n..n + 20);
        pane.m.poke();
        n += 20;
    }
    let during = pane.m.stats().turns - turns;
    // 600 ms at one turn per 50 ms, with the turns already due on top.
    assert!(during <= 40, "{during} turns in a 600 ms flood");
    pane.settle();
    assert_copy_is_fresh(&pane);
}

#[test]
fn a_long_line_at_the_oldest_end_of_a_flood_gap_is_filled_whole() {
    let shared = new_shared(24, 80);
    let line = format!("{} needle", counting_line(5 * 1024 * 1024));
    for piece in line.as_bytes().chunks(256 * 1024) {
        feed(&shared, std::str::from_utf8(piece).expect("ascii"));
    }
    feed(&shared, "\r\n");
    feed_lines(&shared, 0..40_000);
    let mut pane = Pane::on(shared, test_config());
    pane.settle();
    pane.search("needle");
    assert_copy_is_fresh(&pane);
    assert_matches_are_fresh(&pane);
    assert_eq!(pane.seen.progress.map(|p| p.1), Some(Progress::Complete));
}
