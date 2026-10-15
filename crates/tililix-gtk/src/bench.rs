//! Bench instrumentation, compiled only with the `bench` feature. A bench
//! build's primary instance buffers timestamped events (format:
//! [`tililix_core::bench`]) and writes them to
//! `$XDG_RUNTIME_DIR/tililix-bench-<pid>.log` at each prompt marker and
//! when the application stops; the final write adds one `lockhist` line per
//! lock site, cumulative since start-up (the kit keeps the last line per site),
//! then one `framestats` line per pane that drew a GL frame, one `drawlock` line per pane
//! whose draws took the terminal lock, and a `boosts` line once a parse-thread boost was
//! answered. Each frame-clock paint phase on the main thread adds one buffered `paint` line
//! ([`PaintSplit`]). Each `paint` line ends in the cumulative draw-lock figures, then the
//! draw-lock hold time and hold count since start-up, the longest hold since the previous
//! `paint` line, and the grid upload bytes since start-up, so any window's figures are the
//! difference of two lines.
//! CLI clients never initialise the recorder, so a client run from a bench
//! build writes nothing.

use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
use std::ffi::OsString;
use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::os::unix::fs::{FileExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use glib::prelude::ObjectExt;
use tililix_core::bench;
use tililix_render::clock::thread_cpu_time;
use tililix_render::types::FrameStats;

static RECORDER: OnceLock<Recorder> = OnceLock::new();

/// Big enough that a run's few thousand short lines never reach the disk
/// between prompt markers.
const BUFFER: usize = 1 << 20;

/// Keys of a `framestats` line after `pane=`, in order; each value is a per-pane sum.
const FRAME_KEYS: [&str; 14] = [
    "frames",
    "cpu_us",
    "draws",
    "rows",
    "rebuilt",
    "up_atlas",
    "up_inst",
    "up_img",
    "tex_alloc",
    "growths",
    "resets",
    "raster",
    "hits",
    "misses",
];
/// Index of the frame CPU in `FrameTotals`: summed in ns, written in µs.
const CPU: usize = 1;

/// One pane's sums, indexed like `FRAME_KEYS`.
type FrameTotals = [u64; FRAME_KEYS.len()];

/// Where the instance with process id `pid` writes its log: the user's
/// private runtime directory, else the temp directory (also where the bench
/// runner looks).
fn log_path(runtime_dir: Option<OsString>, pid: u32) -> PathBuf {
    runtime_dir
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join(format!("tililix-bench-{pid}.log"))
}

/// The open log, shared by the GTK thread and the PTY writer task.
struct Recorder {
    out: Mutex<BufWriter<File>>,
    failed: AtomicBool,
    /// Main-thread terminal-lock waits, indexed like `LockSite::ALL`.
    lock_waits: Mutex<[bench::LockWaitHistogram; bench::LockSite::ALL.len()]>,
    /// Per-pane frame sums, written at the final flush only.
    frames: Mutex<BTreeMap<u32, FrameTotals>>,
    /// Per-pane draw-lock attempts, written at the final flush only.
    draw_locks: Mutex<BTreeMap<u32, DrawLockCounts>>,
    /// Per-pane pacing counts (now, deferred, fired, animate), written at the
    /// final flush only.
    pacing: Mutex<BTreeMap<u32, [u64; 4]>>,
    /// Per-window slow ticks run and those that fired, keyed by the window's
    /// pacer id.
    pacer: Mutex<BTreeMap<u32, [u64; 2]>>,
    /// Parse-thread boost answers: accepted, refused.
    boosts: [AtomicU64; 2],
    /// Time every draw held the terminal lock to copy its snapshot, ns, since start-up.
    draw_hold_ns: AtomicU64,
    /// Draws that held the terminal lock, since start-up.
    draw_holds: AtomicU64,
    /// Longest single hold since the last `paint` line, ns; each `paint` line takes and resets it.
    draw_hold_max_ns: AtomicU64,
    /// Cell-grid bytes uploaded by every rendered frame, since start-up.
    grid_bytes: AtomicU64,
}

impl Recorder {
    /// Creates `path` (mode 0600) and writes the header. `create_new` refuses
    /// an existing file or symlink, so nothing planted in a shared temp
    /// directory can redirect or truncate another file.
    fn open(path: &Path) -> io::Result<Self> {
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)?;
        let mut out = BufWriter::with_capacity(BUFFER, file);
        bench::write_header(&mut out, std::process::id())?;
        Ok(Self {
            out: Mutex::new(out),
            failed: AtomicBool::new(false),
            lock_waits: Mutex::new(Default::default()),
            frames: Mutex::new(BTreeMap::new()),
            draw_locks: Mutex::new(BTreeMap::new()),
            pacing: Mutex::new(BTreeMap::new()),
            pacer: Mutex::new(BTreeMap::new()),
            boosts: Default::default(),
            draw_hold_ns: AtomicU64::new(0),
            draw_holds: AtomicU64::new(0),
            draw_hold_max_ns: AtomicU64::new(0),
            grid_bytes: AtomicU64::new(0),
        })
    }

    /// Appends one event stamped `t_us`. A prompt marker also flushes the
    /// buffer: the runner follows the file and waits for each prompt before
    /// starting the next flood cycle. Markers come once per prompt, so this
    /// costs one write per cycle, after the marker's timestamp was taken.
    fn write(&self, t_us: i64, event: &bench::Event) {
        let mut out = self.out.lock().unwrap_or_else(|e| e.into_inner());
        let result = bench::write_event(&mut *out, t_us, event).and_then(|()| {
            if matches!(event, bench::Event::Marker { .. }) {
                out.flush()
            } else {
                Ok(())
            }
        });
        if let Err(e) = result {
            self.fail(&e);
        }
    }

    /// Counts one main-thread lock wait at `site`.
    fn record_lock_wait(&self, site: bench::LockSite, wait: std::time::Duration) {
        if let Some(i) = bench::LockSite::ALL.iter().position(|s| *s == site) {
            self.lock_waits.lock().unwrap_or_else(|e| e.into_inner())[i].record_wait(wait);
        }
    }

    /// Counts one draw's terminal-lock attempt of `pane`.
    fn record_draw_lock(&self, pane: u32, blocked: bool, skipped: bool) {
        self.draw_locks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(pane)
            .or_default()
            .note(blocked, skipped);
    }

    /// Adds one draw's terminal-lock hold.
    fn record_draw_hold(&self, held: std::time::Duration) {
        let ns = u64::try_from(held.as_nanos()).unwrap_or(u64::MAX);
        self.draw_hold_ns.fetch_add(ns, Ordering::Relaxed);
        self.draw_holds.fetch_add(1, Ordering::Relaxed);
        self.draw_hold_max_ns.fetch_max(ns, Ordering::Relaxed);
    }

    /// Counts one answer to a parse-thread boost.
    fn record_boost(&self, ok: bool) {
        self.boosts[usize::from(!ok)].fetch_add(1, Ordering::Relaxed);
    }

    /// Draw-site waits and their total (ns), then draw-lock attempts and skips over every
    /// pane, all since start-up.
    fn draw_lock_totals(&self) -> [u64; 4] {
        let (waits, wait_ns) = bench::LockSite::ALL
            .iter()
            .position(|s| *s == bench::LockSite::Draw)
            .map_or((0, 0), |i| {
                let hists = self.lock_waits.lock().unwrap_or_else(|e| e.into_inner());
                (hists[i].count(), hists[i].sum_ns())
            });
        let (attempts, skips) = self
            .draw_locks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .fold((0, 0), |(a, s), c| (a + c.attempts, s + c.skipped));
        [waits, wait_ns, attempts, skips]
    }

    /// Adds one frame of `pane`; sums saturate, so a long session cannot wrap them.
    fn record_frame(&self, pane: u32, cpu: std::time::Duration, stats: &FrameStats) {
        let frame: FrameTotals = [
            1,
            u64::try_from(cpu.as_nanos()).unwrap_or(u64::MAX),
            stats.draw_calls.into(),
            stats.rows_in_frame.into(),
            stats.rows_rebuilt.into(),
            stats.upload_atlas_bytes,
            stats.upload_instance_bytes,
            stats.upload_image_bytes,
            stats.texture_bytes_allocated,
            stats.atlas_growths.into(),
            stats.atlas_resets.into(),
            stats.glyphs_rasterized.into(),
            stats.shape_hits.into(),
            stats.shape_misses.into(),
        ];
        self.grid_bytes
            .fetch_add(stats.grid_upload_bytes, Ordering::Relaxed);
        let mut frames = self.frames.lock().unwrap_or_else(|e| e.into_inner());
        let sums = frames.entry(pane).or_insert([0; FRAME_KEYS.len()]);
        for (sum, n) in sums.iter_mut().zip(frame) {
            *sum = sum.saturating_add(n);
        }
    }

    /// Counts one pacing decision of `pane`; sums saturate.
    fn record_pacing(&self, pane: u32, event: PacingEvent) {
        let slot = match event {
            PacingEvent::Now => 0,
            PacingEvent::Deferred => 1,
            PacingEvent::Fired => 2,
            PacingEvent::Animate => 3,
        };
        let mut pacing = self.pacing.lock().unwrap_or_else(|e| e.into_inner());
        let counts = pacing.entry(pane).or_insert([0; 4]);
        counts[slot] = counts[slot].saturating_add(1);
    }

    /// Counts one slow tick of `window`, and whether it fired.
    fn record_pacer_tick(&self, window: u32, fired: bool) {
        let mut pacer = self.pacer.lock().unwrap_or_else(|e| e.into_inner());
        let counts = pacer.entry(window).or_insert([0; 2]);
        counts[0] = counts[0].saturating_add(1);
        counts[1] = counts[1].saturating_add(u64::from(fired));
    }

    /// Writes one `lockhist` line per site (every wait since start-up, never
    /// reset), then one `framestats` line per pane in pane order, then the
    /// `drawlock` lines and the `boosts` line, then one `pacing` line per paced
    /// pane and one `pacer` line per window whose slow tick ran, then every
    /// buffered event. Called only at application stop; marker flushes go
    /// through `write` and add neither. A failure voids the run like a failed
    /// write does; it is never returned.
    fn flush(&self) {
        let mut out = self.out.lock().unwrap_or_else(|e| e.into_inner());
        let waits = self
            .lock_waits
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let frames = self
            .frames
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let draw_locks = self
            .draw_locks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let pacing = self
            .pacing
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let pacer = self.pacer.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let boosts = self.boosts.each_ref().map(|n| n.load(Ordering::Relaxed));
        let result = bench::LockSite::ALL
            .iter()
            .zip(&waits)
            .try_for_each(|(site, hist)| hist.write_line(&mut *out, *site))
            .and_then(|()| {
                frames
                    .iter()
                    .try_for_each(|(pane, sums)| write_framestats(&mut *out, *pane, sums))
            })
            .and_then(|()| {
                draw_locks
                    .iter()
                    .try_for_each(|(pane, counts)| counts.write_line(&mut *out, *pane))
            })
            .and_then(|()| write_boosts(&mut *out, boosts))
            .and_then(|()| write_pacing(&mut *out, &pacing, &pacer))
            .and_then(|()| out.flush());
        if let Err(e) = result {
            self.fail(&e);
        }
    }

    /// Appends one `paint` line, ending in the cumulative draw-lock figures, then the draw-lock
    /// hold time and hold count since start-up, the longest hold since the previous `paint`
    /// line, and the grid upload bytes since start-up; it reaches the file with the next flush,
    /// or earlier when the buffer fills. Per-phase deltas give the kit each phase's holds, so
    /// it can take a median that one preempted hold cannot move.
    fn write_paint(&self, t_us: i64, split: &PaintSplit) {
        let [waits, wait_ns, attempts, skips] = self.draw_lock_totals();
        let (hold, holds, longest, grid) = (
            self.draw_hold_ns.load(Ordering::Relaxed),
            self.draw_holds.load(Ordering::Relaxed),
            self.draw_hold_max_ns.swap(0, Ordering::Relaxed),
            self.grid_bytes.load(Ordering::Relaxed),
        );
        let mut out = self.out.lock().unwrap_or_else(|e| e.into_inner());
        let (all, draw, ours) = (split.phase, split.draw, split.ours);
        let result = writeln!(
            out,
            "paint t={t_us} wall={} cpu={} rq={} draw_wall={} draw_cpu={} draw_rq={} \
             ours_wall={} ours_cpu={} ours_rq={} calls={} renders={} draw_waits={waits} \
             draw_wait_ns={wait_ns} draw_attempts={attempts} draw_skips={skips} \
             draw_hold_ns={hold} draw_holds={holds} draw_hold_max_ns={longest} grid_bytes={grid}",
            all.wall_ns / 1_000,
            all.cpu_ns / 1_000,
            all.rq_ns / 1_000,
            draw.wall_ns / 1_000,
            draw.cpu_ns / 1_000,
            draw.rq_ns / 1_000,
            ours.wall_ns / 1_000,
            ours.cpu_ns / 1_000,
            ours.rq_ns / 1_000,
            split.calls,
            split.renders,
        );
        if let Err(e) = result {
            self.fail(&e);
        }
    }

    /// Logs the first write error only: one is enough to void the run.
    fn fail(&self, e: &io::Error) {
        if !self.failed.swap(true, Ordering::Relaxed) {
            log::warn!("bench: write failed, the bench log is incomplete: {e}");
        }
    }
}

/// Writes `framestats pane=<n>` followed by each `FRAME_KEYS` entry and its sum.
fn write_framestats(out: &mut impl Write, pane: u32, sums: &FrameTotals) -> io::Result<()> {
    write!(out, "framestats pane={pane}")?;
    for (i, (key, sum)) in FRAME_KEYS.iter().zip(sums).enumerate() {
        let value = if i == CPU { sum / 1_000 } else { *sum };
        write!(out, " {key}={value}")?;
    }
    writeln!(out)
}

/// Writes `pacing pane=<n> now=<n> deferred=<n> fired=<n> animate=<n>` per
/// pane, then `pacer window=<n> ticks=<n> fires=<n>` per window whose slow
/// tick ran.
fn write_pacing(
    out: &mut impl Write,
    pacing: &BTreeMap<u32, [u64; 4]>,
    pacer: &BTreeMap<u32, [u64; 2]>,
) -> io::Result<()> {
    for (pane, [now, deferred, fired, animate]) in pacing {
        writeln!(
            out,
            "pacing pane={pane} now={now} deferred={deferred} fired={fired} animate={animate}"
        )?;
    }
    for (window, [ticks, fires]) in pacer {
        writeln!(out, "pacer window={window} ticks={ticks} fires={fires}")?;
    }
    Ok(())
}

/// What the pacer did with one draw request of a pane, or what a slow tick
/// asked of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PacingEvent {
    /// Drawn at once (focused, or a leading edge).
    Now,
    /// Held for the slow tick.
    Deferred,
    /// Drawn by a slow tick.
    Fired,
    /// Animated by a slow tick.
    Animate,
}

/// Counts one pacing decision of `pane`; nothing happens before `init`.
pub(crate) fn record_pacing(pane: Option<u32>, event: PacingEvent) {
    if let Some(recorder) = RECORDER.get() {
        recorder.record_pacing(pane.unwrap_or(0), event);
    }
}

/// Counts one slow tick of the window whose pacer id is `window`; nothing
/// happens before `init`.
pub(crate) fn record_pacer_tick(window: u32, fired: bool) {
    if let Some(recorder) = RECORDER.get() {
        recorder.record_pacer_tick(window, fired);
    }
}

/// One pane's draw-lock attempts: how many skipped (try-lock timed out) or blocked (no
/// budget), and the longest run of skips with no acquisition between them.
#[derive(Debug, Default, Clone, Copy)]
struct DrawLockCounts {
    attempts: u64,
    skipped: u64,
    blocked: u64,
    run: u64,
    max_run: u64,
}

impl DrawLockCounts {
    /// Folds in one attempt; any attempt that did not skip acquired the lock and ends a run.
    fn note(&mut self, blocked: bool, skipped: bool) {
        self.attempts += 1;
        self.blocked += u64::from(blocked);
        if skipped {
            self.skipped += 1;
            self.run += 1;
            self.max_run = self.max_run.max(self.run);
        } else {
            self.run = 0;
        }
    }

    /// `drawlock pane=<n> attempts=<n> skipped=<n> blocked=<n> max_consecutive_skips=<n>`.
    fn write_line(&self, out: &mut impl Write, pane: u32) -> io::Result<()> {
        writeln!(
            out,
            "drawlock pane={pane} attempts={} skipped={} blocked={} max_consecutive_skips={}",
            self.attempts, self.skipped, self.blocked, self.max_run
        )
    }
}

/// `boosts ok=<n> refused=<n>`, written only once a boost was answered.
fn write_boosts(out: &mut impl Write, [ok, refused]: [u64; 2]) -> io::Result<()> {
    if ok + refused == 0 {
        return Ok(());
    }
    writeln!(out, "boosts ok={ok} refused={refused}")
}

/// Opens this process's bench log. Call once, in the primary instance,
/// before the first pane exists.
pub(crate) fn init() {
    let path = log_path(std::env::var_os("XDG_RUNTIME_DIR"), std::process::id());
    match Recorder::open(&path) {
        Ok(recorder) => {
            let _ = RECORDER.set(recorder);
            tililix_term::shared::set_lock_wait_recorder(record_lock_wait);
            log::info!("bench events go to {}", path.display());
        }
        Err(e) => log::warn!("bench: cannot create {}: {e}", path.display()),
    }
}

/// Writes buffered events to the file; called once the application has stopped.
pub(crate) fn flush() {
    if let Some(recorder) = RECORDER.get() {
        recorder.flush();
    }
}

/// Receives each main-thread terminal-lock wait from `tililix-term`.
fn record_lock_wait(site: bench::LockSite, wait: std::time::Duration) {
    if let Some(recorder) = RECORDER.get() {
        recorder.record_lock_wait(site, wait);
    }
}

/// Appends `event` stamped now; nothing happens before `init`.
pub(crate) fn record(event: bench::Event) {
    if let Some(recorder) = RECORDER.get() {
        recorder.write(glib::monotonic_time(), &event);
    }
}

/// Sums FrameStats and frame CPU per pane; written at the final flush only, one line per pane:
/// "framestats pane=<n> frames=<n> cpu_us=<sum> draws=<n> rows=<n> rebuilt=<n> up_atlas=<B>
///  up_inst=<B> up_img=<B> tex_alloc=<B> growths=<n> resets=<n> raster=<n> hits=<n> misses=<n>\n"
/// `frames` counts calls; `cpu` is the frame's main-thread CPU time. Nothing happens before `init`.
pub(crate) fn record_frame(
    pane: Option<u32>,
    cpu: std::time::Duration,
    stats: &tililix_render::types::FrameStats,
) {
    if let Some(recorder) = RECORDER.get() {
        recorder.record_frame(pane.unwrap_or(0), cpu, stats);
    }
}

/// Counts one draw's terminal-lock attempt of `pane` (0 when unnumbered): `blocked` when it
/// waited without a budget, `skipped` when its try-lock timed out. Nothing happens before `init`.
pub(crate) fn record_draw_lock(pane: Option<u32>, blocked: bool, skipped: bool) {
    if let Some(recorder) = RECORDER.get() {
        recorder.record_draw_lock(pane.unwrap_or(0), blocked, skipped);
    }
}

/// Adds the time one draw held the terminal lock to copy its snapshot; `paint` lines carry
/// the running total. Nothing happens before `init`.
pub(crate) fn record_draw_hold(held: std::time::Duration) {
    if let Some(recorder) = RECORDER.get() {
        recorder.record_draw_hold(held);
    }
}

/// Counts one answer to a parse-thread boost. Nothing happens before `init`.
pub(crate) fn record_boost(ok: bool) {
    if let Some(recorder) = RECORDER.get() {
        recorder.record_boost(ok);
    }
}

/// A main-thread instant: wall, thread CPU and cumulative run-queue delay.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Mark {
    t_us: i64,
    wall: std::time::Instant,
    cpu: std::time::Duration,
    rq_ns: u64,
}

impl Mark {
    /// Reads all four clocks back to back on the calling (main) thread.
    fn now() -> Self {
        Self {
            t_us: glib::monotonic_time(),
            wall: std::time::Instant::now(),
            cpu: thread_cpu_time(),
            rq_ns: run_queue_ns(),
        }
    }
}

/// Main-thread time between two marks. Wall minus CPU minus run-queue delay is the time the
/// thread slept: GL fence and finish waits, swap throttling, any lock.
#[derive(Debug, Default, Clone, Copy)]
struct Span {
    wall_ns: u64,
    cpu_ns: u64,
    rq_ns: u64,
}

impl Span {
    /// `to` minus `from` per clock, in ns; CPU and run-queue deltas saturate at 0.
    fn between(from: &Mark, to: &Mark) -> Self {
        let ns = |d: std::time::Duration| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX);
        Self {
            wall_ns: ns(to.wall.duration_since(from.wall)),
            cpu_ns: ns(to.cpu.saturating_sub(from.cpu)),
            rq_ns: to.rq_ns.saturating_sub(from.rq_ns),
        }
    }

    /// Accumulates `other` field by field, saturating.
    fn add(&mut self, other: Self) {
        self.wall_ns = self.wall_ns.saturating_add(other.wall_ns);
        self.cpu_ns = self.cpu_ns.saturating_add(other.cpu_ns);
        self.rq_ns = self.rq_ns.saturating_add(other.rq_ns);
    }
}

/// One paint phase of a frame clock: GTK snapshots the widget tree (our panes draw inside
/// it) and `gsk_renderer_render` composites and presents. `phase` covers all of it, `draw`
/// the panes' draws, `ours` the `Presenter::frame` calls within them. Draw minus ours is the
/// snapshot refresh (terminal lock); phase minus draw is GSK's share.
#[derive(Debug, Default, Clone, Copy)]
struct PaintSplit {
    phase: Span,
    draw: Span,
    ours: Span,
    calls: u32,
    renders: u32,
}

/// Main-thread paint-phase accounting; the phase starts at the last pre-paint phase's end.
#[derive(Default)]
struct PaintProbe {
    clocks: Vec<glib::WeakRef<gdk4::FrameClock>>,
    start: Option<Mark>,
    split: PaintSplit,
}

thread_local! {
    static PAINT: RefCell<PaintProbe> = RefCell::default();
    /// This thread's schedstat, opened on first use; None where procfs refuses it.
    static SCHEDSTAT: Option<File> = File::open("/proc/thread-self/schedstat").ok();
}

/// The calling thread's cumulative run-queue delay (ns, schedstat field 2); 0 when unreadable,
/// so blocked time then also counts preemption.
fn run_queue_ns() -> u64 {
    SCHEDSTAT
        .with(|file| {
            let mut buf = [0u8; 96];
            let n = file.as_ref()?.read_at(&mut buf, 0).ok()?;
            std::str::from_utf8(&buf[..n])
                .ok()?
                .split_whitespace()
                .nth(1)?
                .parse()
                .ok()
        })
        .unwrap_or(0)
}

/// Starts logging a `paint` line per paint phase of `clock`; once per clock, main thread,
/// nothing before `init`. The handlers run after GDK's own (connect-after), so the phase
/// starts once before-paint, update and layout are done and ends after the surface rendered.
pub(crate) fn watch_paint(clock: &gdk4::FrameClock) {
    if RECORDER.get().is_none() {
        return;
    }
    let fresh = PAINT.with_borrow_mut(|probe| {
        probe.clocks.retain(|weak| weak.upgrade().is_some());
        if probe
            .clocks
            .iter()
            .any(|weak| weak.upgrade().as_ref() == Some(clock))
        {
            return false;
        }
        probe.clocks.push(clock.downgrade());
        true
    });
    if !fresh {
        return;
    }
    for phase in ["before-paint", "update", "layout"] {
        clock.connect_local(phase, true, |_| {
            PAINT.with_borrow_mut(|probe| {
                probe.start = Some(Mark::now());
                probe.split = PaintSplit::default();
            });
            None
        });
    }
    clock.connect_local("paint", true, |_| {
        let end = Mark::now();
        let done = PAINT.with_borrow_mut(|probe| {
            let start = probe.start.take()?;
            let mut split = std::mem::take(&mut probe.split);
            split.phase = Span::between(&start, &end);
            Some((start.t_us, split))
        });
        if let (Some((t_us, split)), Some(recorder)) = (done, RECORDER.get()) {
            recorder.write_paint(t_us, &split);
        }
        None
    });
}

/// Marks the start of a pane's draw or `Presenter::frame` call; None before `init`.
pub(crate) fn pane_mark() -> Option<Mark> {
    RECORDER.get().map(|_| Mark::now())
}

/// Adds a pane's whole draw (snapshot refresh under the terminal lock, then its
/// `Presenter::frame`), begun at `start`, to the current paint phase.
pub(crate) fn pane_draw_end(start: Option<Mark>) {
    add_to_phase(start, |split, span| split.draw.add(span));
}

/// Adds a `Presenter::frame` call begun at `start` to the current paint phase; `rendered`
/// when it built a frame.
pub(crate) fn pane_frame_end(start: Option<Mark>, rendered: bool) {
    add_to_phase(start, |split, span| {
        split.ours.add(span);
        split.calls += 1;
        split.renders += u32::from(rendered);
    });
}

/// Applies the span from `start` to now to the open paint phase; outside one, drops it.
fn add_to_phase(start: Option<Mark>, apply: impl FnOnce(&mut PaintSplit, Span)) {
    let Some(start) = start else {
        return;
    };
    let span = Span::between(&start, &Mark::now());
    PAINT.with_borrow_mut(|probe| {
        if probe.start.is_some() {
            apply(&mut probe.split, span);
        }
    });
}

/// Logs a key press reaching `pane`'s handler.
pub(crate) fn key_pressed(pane: Option<u32>, keyval: gdk4::Key) {
    use glib::translate::IntoGlib;
    record(bench::Event::Key {
        pane: pane.unwrap_or(0),
        keyval: keyval.into_glib(),
    });
}

/// Logs a PTY entry the kernel has fully taken (called by [`PtyWriteObserver`]).
pub(crate) fn pty_written(pane: u32, bytes: &[u8]) {
    record(bench::Event::PtyWrite {
        pane,
        len: bytes.len(),
        first: bytes.first().copied().unwrap_or(0),
    });
}

/// Frames awaiting their presentation time; GDK keeps about this many timings.
const MAX_UNPRESENTED: usize = 16;

/// Appends `event` stamped `t_us`, a GDK frame time on the same clock.
fn record_at(t_us: i64, event: bench::Event) {
    if let Some(recorder) = RECORDER.get() {
        recorder.write(t_us, &event);
    }
}

/// A pane's echo and marker scanners, fed on its parse thread under the terminal lock.
///
/// The feeding side never touches the recorder: it stamps each event at scan
/// time and buffers it. The main thread hands the buffer to the recorder in
/// the wake callback, outside every lock, so marker flushes (file writes)
/// never run under the terminal lock.
#[derive(Debug)]
pub(crate) struct BenchTap {
    pane: u32,
    scanners: Mutex<(bench::EchoScanner, bench::MarkerScanner)>,
    /// Echo bytes parsed so far, read by the main thread inside its refresh closure.
    echo_count: AtomicU64,
    /// Events scanned but not yet logged, with their scan-time stamps (µs).
    pending: Mutex<Vec<(i64, bench::Event)>>,
}

impl BenchTap {
    pub(crate) fn new(pane: u32) -> Self {
        Self {
            pane,
            scanners: Mutex::new((
                bench::EchoScanner::default(),
                bench::MarkerScanner::default(),
            )),
            echo_count: AtomicU64::new(0),
            pending: Mutex::new(Vec::new()),
        }
    }

    /// Main thread, no lock held: logs every buffered event in scan order
    /// with its scan-time stamp. A marker among them flushes the log here.
    pub(crate) fn drain_to_log(&self) {
        let events = std::mem::take(&mut *self.pending.lock().unwrap_or_else(|e| e.into_inner()));
        for (t_us, event) in events {
            record_at(t_us, event);
        }
    }

    #[cfg(test)]
    fn pending_len(&self) -> usize {
        self.pending.lock().unwrap_or_else(|e| e.into_inner()).len()
    }

    /// Allows one more echo byte. Call before writing the typed letter: the
    /// parse thread may parse its echo as soon as the write returns.
    pub(crate) fn expect_echo(&self) {
        self.scanners
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .0
            .expect_echo();
    }

    /// Echo bytes parsed so far, on any thread.
    pub(crate) fn echo_count(&self) -> u64 {
        self.echo_count.load(Ordering::Acquire)
    }
}

impl tililix_term::parse::FeedTap for BenchTap {
    fn on_fed(&self, slice: &[u8]) {
        let now = glib::monotonic_time();
        let mut scanners = self.scanners.lock().unwrap_or_else(|e| e.into_inner());
        let (echo, marker) = &mut *scanners;
        let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        if marker.scan(slice) {
            pending.push((now, bench::Event::Marker { pane: self.pane }));
        }
        let pane = self.pane;
        echo.scan(slice, |idx, byte| {
            pending.push((now, bench::Event::Echo { pane, idx, byte }));
        });
        self.echo_count.store(echo.count(), Ordering::Release);
    }
}

/// One pane's main-thread bench state. The frame fields pair each painted
/// frame with the echoes its snapshot showed; scanning lives in the [`BenchTap`].
#[derive(Debug, Default)]
pub(crate) struct PaneBench {
    /// The pane's tap, shared with its parse thread.
    tap: Option<Arc<BenchTap>>,
    /// Echo count read inside the last refresh closure.
    snapshot_echo: u64,
    /// Frame counter and echo count of this frame's draw, logged at after-paint.
    drawn: Option<(i64, u64)>,
    /// Logged frames whose presentation time is not known yet.
    unpresented: VecDeque<i64>,
    after_paint: Option<(gdk4::FrameClock, glib::SignalHandlerId)>,
    /// Reply queue (high-water bytes, drops) last logged.
    last_reply: (u64, u64),
    /// Event queue (high-water bytes, notifications dropped) last logged.
    last_events: (u64, u64),
}

impl PaneBench {
    /// Logs each queue's high-water mark and drop count when either rose since
    /// the last call; true when it logged anything. Called from the wake callback.
    pub(crate) fn queue_stats(
        &mut self,
        pane: u32,
        writer: Option<tililix_pty::writer::WriterStats>,
        events: tililix_term::shared::EventStats,
    ) -> bool {
        let as_u64 = |n: usize| u64::try_from(n).unwrap_or(u64::MAX);
        let mut logged = false;
        if let Some(w) = writer {
            let reply = (as_u64(w.reply_high_water), w.replies_dropped);
            if reply != self.last_reply {
                self.last_reply = reply;
                record_queue_stats(pane, bench::QueueKind::Reply, reply.0, reply.1);
                logged = true;
            }
        }
        let ev = (
            as_u64(events.high_water_bytes),
            events.notifications_dropped,
        );
        if ev != self.last_events {
            self.last_events = ev;
            record_queue_stats(pane, bench::QueueKind::Events, ev.0, ev.1);
            logged = true;
        }
        logged
    }

    /// Attaches the pane's tap (made once the pane number is known).
    pub(crate) fn set_tap(&mut self, tap: Arc<BenchTap>) {
        self.tap = Some(tap);
    }

    /// The tap, for the parse thread's `ParseConfig`.
    pub(crate) fn tap(&self) -> Option<Arc<BenchTap>> {
        self.tap.clone()
    }

    /// Allows one more echo byte: the pane is about to write a typed letter to its PTY.
    pub(crate) fn expect_echo(&mut self) {
        if let Some(tap) = &self.tap {
            tap.expect_echo();
        }
    }

    /// Notes the echo count while the terminal is locked for a snapshot, so the
    /// frame drawn from it claims exactly the echoes it shows.
    pub(crate) fn note_snapshot(&mut self) {
        self.snapshot_echo = self.tap.as_ref().map_or(0, |tap| tap.echo_count());
    }

    /// Notes that the pane is drawing frame `counter` from the snapshot noted last.
    pub(crate) fn on_draw(&mut self, counter: i64) {
        self.drawn = Some((counter, self.snapshot_echo));
    }

    /// At the frame's end, logs the frame drawn in it, then the presentation
    /// time of every earlier frame whose timings are complete. Xvfb has no
    /// compositor, so presentation times are usually 0 there and the kit falls
    /// back to the frame end.
    pub(crate) fn on_after_paint(&mut self, pane: Option<u32>, clock: &gdk4::FrameClock) {
        let n = pane.unwrap_or(0);
        if let Some((counter, echo)) = self.drawn.take() {
            record(bench::Event::Frame {
                pane: n,
                counter,
                echo,
            });
            if self.unpresented.len() == MAX_UNPRESENTED {
                self.unpresented.pop_front();
            }
            self.unpresented.push_back(counter);
        }
        while let Some(&counter) = self.unpresented.front() {
            let Some(timings) = clock.timings(counter) else {
                // Dropped from GDK's history: its presentation time is lost.
                self.unpresented.pop_front();
                continue;
            };
            if !timings.is_complete() {
                break;
            }
            self.unpresented.pop_front();
            let presented = timings.presentation_time();
            if presented > 0 {
                record_at(presented, bench::Event::Present { pane: n, counter });
            }
        }
    }

    /// Starts logging frames from `clock`, dropping any previous clock's handler.
    pub(crate) fn watch_frames(&mut self, clock: gdk4::FrameClock, handler: glib::SignalHandlerId) {
        self.unwatch_frames();
        self.after_paint = Some((clock, handler));
    }

    /// Stops logging frames (the pane surface left its toplevel).
    pub(crate) fn unwatch_frames(&mut self) {
        if let Some((clock, handler)) = self.after_paint.take() {
            clock.disconnect(handler);
        }
        self.drawn = None;
        self.unpresented.clear();
    }
}

/// Logs a bounded queue's high-water mark (bytes) and drop count for `pane`.
/// Callers record only when one of them rises, so a flood adds a handful of
/// lines, not one per reply or event.
pub(crate) fn record_queue_stats(pane: u32, kind: bench::QueueKind, high_water: u64, dropped: u64) {
    record(bench::Event::QueueStats {
        pane,
        kind,
        high_water,
        dropped,
    });
}

/// Logs every PTY entry once the kernel has taken all of it, on whichever
/// thread wrote it: the main thread for direct writes, the drain task otherwise.
pub(crate) struct PtyWriteObserver(pub(crate) u32);

impl tililix_pty::writer::WriteObserver for PtyWriteObserver {
    fn on_written(&self, _kind: tililix_pty::writer::EntryKind, bytes: &[u8]) {
        pty_written(self.0, bytes);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;
    use std::time::Duration;
    use tililix_core::bench::Event;
    use tililix_core::bench::LockSite;

    fn temp_log(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "tililix-bench-test-{}-{name}.log",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        path
    }

    /// Echoes are counted on the feeding thread and read from any other.
    #[test]
    fn the_tap_counts_echoes_fed_on_another_thread() {
        use tililix_term::parse::FeedTap;
        let tap = std::sync::Arc::new(BenchTap::new(3));
        tap.expect_echo();
        tap.expect_echo();
        let fed = tap.clone();
        std::thread::spawn(move || {
            fed.on_fed(b"\x1b[1ma");
            fed.on_fed(b"bz");
        })
        .join()
        .expect("feeding thread");
        assert_eq!(tap.echo_count(), 2, "only the two expected letters count");
    }

    /// A frame's echo index is the one noted with its snapshot, not a later one.
    #[test]
    fn a_frame_reports_the_echo_count_of_its_snapshot() {
        use tililix_term::parse::FeedTap;
        let tap = std::sync::Arc::new(BenchTap::new(3));
        let mut pane = PaneBench::default();
        pane.set_tap(tap.clone());
        pane.expect_echo();
        tap.on_fed(b"a");
        pane.note_snapshot();
        pane.expect_echo();
        tap.on_fed(b"b");
        pane.on_draw(9);
        assert_eq!(pane.drawn, Some((9, 1)));
    }

    /// Queue stats are logged only when a high-water mark or drop count rose.
    #[test]
    fn queue_stats_log_only_changes() {
        let mut pane = PaneBench::default();
        let writer = tililix_pty::writer::WriterStats {
            reply_high_water: 10,
            ..Default::default()
        };
        let events = tililix_term::shared::EventStats {
            high_water_bytes: 300,
            ..Default::default()
        };
        assert!(pane.queue_stats(1, Some(writer), events));
        assert!(!pane.queue_stats(1, Some(writer), events), "nothing rose");
        let events = tililix_term::shared::EventStats {
            notifications_dropped: 1,
            ..events
        };
        assert!(pane.queue_stats(1, Some(writer), events));
    }

    /// The feeding thread only buffers: nothing reaches the recorder until
    /// the main thread drains the tap (no file I/O under the terminal lock).
    #[test]
    fn the_tap_buffers_until_drained() {
        use tililix_term::parse::FeedTap;
        let tap = BenchTap::new(3);
        tap.expect_echo();
        tap.on_fed(b"a");
        assert_eq!(tap.pending_len(), 1, "one echo event buffered");
        tap.drain_to_log();
        assert_eq!(tap.pending_len(), 0);
    }

    #[test]
    fn the_log_lives_in_the_runtime_dir_else_the_temp_dir() {
        assert_eq!(
            log_path(Some(OsString::from("/run/user/1000")), 42),
            PathBuf::from("/run/user/1000/tililix-bench-42.log")
        );
        let fallback = std::env::temp_dir().join("tililix-bench-42.log");
        assert_eq!(log_path(None, 42), fallback);
        assert_eq!(log_path(Some(OsString::new()), 42), fallback);
    }

    #[test]
    fn writes_the_header_then_events_on_flush() {
        let path = temp_log("events");
        let recorder = Recorder::open(&path).expect("open the log");
        recorder.write(42, &Event::Marker { pane: 1 });
        recorder.flush();
        let text = std::fs::read_to_string(&path).expect("read the log");
        std::fs::remove_file(&path).expect("remove the log");
        let zero = vec!["0"; 24].join(",");
        assert_eq!(
            text,
            format!(
                "bench v=1 pid={} clock=monotonic-us\nmarker t=42 pane=1\n\
                 lockhist site=key max=0 buckets={zero} count=0 sum_ns=0\n\
                 lockhist site=draw max=0 buckets={zero} count=0 sum_ns=0\n\
                 lockhist site=selection max=0 buckets={zero} count=0 sum_ns=0\n\
                 lockhist site=other max=0 buckets={zero} count=0 sum_ns=0\n",
                std::process::id()
            )
        );
    }

    #[test]
    fn the_final_flush_writes_each_sites_lock_waits() {
        let path = temp_log("lockhist");
        let recorder = Recorder::open(&path).expect("open the log");
        recorder.record_lock_wait(LockSite::Draw, Duration::from_micros(300));
        recorder.record_lock_wait(LockSite::Draw, Duration::from_micros(5));
        recorder.flush();
        let text = std::fs::read_to_string(&path).expect("read the log");
        std::fs::remove_file(&path).expect("remove the log");
        let lines: Vec<&str> = text
            .lines()
            .filter(|l| l.starts_with("lockhist "))
            .collect();
        assert_eq!(lines.len(), LockSite::ALL.len(), "{lines:?}");
        assert_eq!(
            lines[1],
            "lockhist site=draw max=300 buckets=0,0,0,1,0,0,0,0,0,1,0,0,0,0,0,0,0,0,0,0,0,0,0,0 count=2 sum_ns=305000"
        );
    }

    fn some_frame() -> FrameStats {
        FrameStats {
            frames_built: 1,
            draw_calls: 5,
            rows_in_frame: 40,
            rows_rebuilt: 2,
            upload_atlas_bytes: 4096,
            upload_instance_bytes: 640,
            glyphs_rasterized: 3,
            shape_hits: 7,
            shape_misses: 1,
            ..FrameStats::default()
        }
    }

    /// Frames are summed per pane and written once, at the final flush, after the lock waits.
    #[test]
    fn the_final_flush_writes_each_panes_frame_sums() {
        let path = temp_log("framestats");
        let recorder = Recorder::open(&path).expect("open the log");
        recorder.record_frame(2, std::time::Duration::from_micros(1500), &some_frame());
        recorder.record_frame(2, std::time::Duration::from_nanos(700_400), &some_frame());
        recorder.record_frame(
            1,
            std::time::Duration::from_micros(10),
            &FrameStats::default(),
        );
        recorder.flush();
        let text = std::fs::read_to_string(&path).expect("read the log");
        std::fs::remove_file(&path).expect("remove the log");
        let tail: Vec<&str> = text.lines().rev().take(3).collect();
        assert_eq!(
            tail,
            [
                "framestats pane=2 frames=2 cpu_us=2200 draws=10 rows=80 rebuilt=4 \
                 up_atlas=8192 up_inst=1280 up_img=0 tex_alloc=0 growths=0 resets=0 \
                 raster=6 hits=14 misses=2",
                "framestats pane=1 frames=1 cpu_us=10 draws=0 rows=0 rebuilt=0 up_atlas=0 \
                 up_inst=0 up_img=0 tex_alloc=0 growths=0 resets=0 raster=0 hits=0 misses=0",
                "lockhist site=other max=0 buckets=0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0 count=0 sum_ns=0",
            ],
            "{text:?}"
        );
    }

    /// Pacing counts are summed per pane and written once, at the final flush.
    #[test]
    fn pacing_lines_are_written_at_the_final_flush() {
        let path = temp_log("pacing");
        let recorder = Recorder::open(&path).expect("open the log");
        recorder.record_pacing(3, PacingEvent::Now);
        recorder.record_pacing(3, PacingEvent::Deferred);
        recorder.record_pacing(3, PacingEvent::Deferred);
        recorder.record_pacing(3, PacingEvent::Fired);
        recorder.record_pacing(1, PacingEvent::Animate);
        recorder.record_pacer_tick(2, true);
        recorder.record_pacer_tick(2, false);
        recorder.record_pacer_tick(1, false);
        recorder.flush();
        let text = std::fs::read_to_string(&path).expect("read the log");
        std::fs::remove_file(&path).expect("remove the log");
        let lines: Vec<&str> = text
            .lines()
            .filter(|l| l.starts_with("pacing ") || l.starts_with("pacer "))
            .collect();
        assert_eq!(
            lines,
            [
                "pacing pane=1 now=0 deferred=0 fired=0 animate=1",
                "pacing pane=3 now=1 deferred=2 fired=1 animate=0",
                "pacer window=1 ticks=1 fires=0",
                "pacer window=2 ticks=2 fires=1",
            ],
            "{text:?}"
        );
    }

    /// A run that never paced writes no pacing line.
    #[test]
    fn no_pacing_no_pacing_lines() {
        let path = temp_log("pacing-none");
        let recorder = Recorder::open(&path).expect("open the log");
        recorder.flush();
        let text = std::fs::read_to_string(&path).expect("read the log");
        std::fs::remove_file(&path).expect("remove the log");
        assert!(
            !text
                .lines()
                .any(|l| l.starts_with("pacing ") || l.starts_with("pacer ")),
            "{text:?}"
        );
    }

    /// Draw-lock attempts are summed per pane with their longest run of skips, and boost
    /// answers are counted; both come after the frame sums, at the final flush only.
    #[test]
    fn drawlock_and_boost_lines_are_written() {
        let path = temp_log("drawlock");
        let recorder = Recorder::open(&path).expect("open the log");
        recorder.record_draw_lock(2, false, true);
        recorder.record_draw_lock(2, true, false);
        recorder.record_draw_lock(2, false, true);
        recorder.record_draw_lock(2, false, true);
        recorder.record_draw_lock(1, false, false);
        recorder.record_boost(true);
        recorder.record_boost(false);
        recorder.record_boost(false);
        recorder.flush();
        let text = std::fs::read_to_string(&path).expect("read the log");
        std::fs::remove_file(&path).expect("remove the log");
        let tail: Vec<&str> = text.lines().rev().take(3).collect();
        assert_eq!(
            tail,
            [
                "boosts ok=1 refused=2",
                "drawlock pane=2 attempts=4 skipped=3 blocked=1 max_consecutive_skips=2",
                "drawlock pane=1 attempts=1 skipped=0 blocked=0 max_consecutive_skips=0",
            ],
            "{text:?}"
        );
    }

    /// Each paint line carries the cumulative draw-lock figures, so the kit can subtract two
    /// reads around any window.
    #[test]
    fn paint_lines_carry_the_cumulative_draw_lock_figures() {
        let path = temp_log("paint-lock");
        let recorder = Recorder::open(&path).expect("open the log");
        recorder.record_lock_wait(LockSite::Draw, Duration::from_micros(300));
        recorder.record_lock_wait(LockSite::Key, Duration::from_micros(9));
        recorder.record_draw_lock(1, false, true);
        recorder.record_draw_lock(2, true, false);
        recorder.write_paint(5, &PaintSplit::default());
        recorder.flush();
        let text = std::fs::read_to_string(&path).expect("read the log");
        std::fs::remove_file(&path).expect("remove the log");
        let paint = text
            .lines()
            .find(|l| l.starts_with("paint "))
            .expect("a paint line");
        assert!(
            paint.contains(" draw_waits=1 draw_wait_ns=300000 draw_attempts=2 draw_skips=1 "),
            "{paint}"
        );
    }

    /// Each paint line ends in the running totals of draw-lock hold time, holds and grid upload
    /// bytes, plus the longest hold since the previous paint line, so the kit can subtract two
    /// reads around a flood and see each paint phase's holds.
    #[test]
    fn paint_lines_end_in_the_lock_hold_and_grid_bytes_totals() {
        let path = temp_log("paint-hold");
        let recorder = Recorder::open(&path).expect("open the log");
        recorder.record_draw_hold(Duration::from_micros(120));
        recorder.record_draw_hold(Duration::from_nanos(30_500));
        let grid = FrameStats {
            grid_upload_bytes: 4_096,
            ..FrameStats::default()
        };
        recorder.record_frame(1, Duration::from_micros(10), &grid);
        recorder.record_frame(1, Duration::from_micros(10), &grid);
        recorder.write_paint(5, &PaintSplit::default());
        recorder.write_paint(6, &PaintSplit::default());
        recorder.flush();
        let text = std::fs::read_to_string(&path).expect("read the log");
        std::fs::remove_file(&path).expect("remove the log");
        let paints: Vec<&str> = text.lines().filter(|l| l.starts_with("paint ")).collect();
        assert_eq!(paints.len(), 2, "{text}");
        assert!(
            paints[0].ends_with(
                " draw_skips=0 draw_hold_ns=150500 draw_holds=2 draw_hold_max_ns=120000 \
                 grid_bytes=8192"
            ),
            "{}",
            paints[0]
        );
        assert!(
            paints[1]
                .ends_with(" draw_hold_ns=150500 draw_holds=2 draw_hold_max_ns=0 grid_bytes=8192"),
            "the longest hold restarts at each paint line: {}",
            paints[1]
        );
    }

    #[test]
    fn draw_holds_wait_for_init() {
        record_draw_hold(Duration::from_micros(5));
        assert!(RECORDER.get().is_none());
    }

    /// A long session saturates a sum instead of wrapping it.
    #[test]
    fn frame_sums_saturate() {
        let path = temp_log("framestats-saturate");
        let recorder = Recorder::open(&path).expect("open the log");
        let huge = FrameStats {
            upload_atlas_bytes: u64::MAX,
            ..FrameStats::default()
        };
        recorder.record_frame(0, std::time::Duration::MAX, &huge);
        recorder.record_frame(0, std::time::Duration::MAX, &huge);
        recorder.flush();
        let text = std::fs::read_to_string(&path).expect("read the log");
        std::fs::remove_file(&path).expect("remove the log");
        let line = text.lines().last().expect("a framestats line");
        assert!(line.contains(" up_atlas=18446744073709551615 "), "{line}");
        assert!(line.contains(" cpu_us=18446744073709551 "), "{line}");
    }

    #[test]
    fn frames_wait_for_init() {
        record_frame(Some(1), std::time::Duration::ZERO, &FrameStats::default());
        assert!(RECORDER.get().is_none());
    }

    #[test]
    fn a_marker_reaches_the_file_at_once_other_events_wait() {
        let path = temp_log("marker-flush");
        let recorder = Recorder::open(&path).expect("open the log");
        recorder.write(
            1,
            &Event::Key {
                pane: 1,
                keyval: 99,
            },
        );
        let buffered = std::fs::read_to_string(&path).expect("read the log");
        recorder.write(2, &Event::Marker { pane: 1 });
        let flushed = std::fs::read_to_string(&path).expect("read the log");
        std::fs::remove_file(&path).expect("remove the log");
        assert_eq!(buffered, "");
        assert!(
            flushed.ends_with("key t=1 pane=1 keyval=99\nmarker t=2 pane=1\n"),
            "{flushed:?}"
        );
    }

    #[test]
    fn the_log_is_private_to_the_user() {
        use std::os::unix::fs::PermissionsExt;
        let path = temp_log("mode");
        let _recorder = Recorder::open(&path).expect("open the log");
        let mode = std::fs::metadata(&path).expect("stat").permissions().mode() & 0o777;
        std::fs::remove_file(&path).expect("remove the log");
        assert_eq!(mode, 0o600);
    }

    #[test]
    fn an_existing_file_or_symlink_is_never_reused() {
        let path = temp_log("planted");
        std::fs::write(&path, b"planted").expect("plant a file");
        let refused = Recorder::open(&path).err().map(|e| e.kind());
        let kept = std::fs::read(&path).expect("read the planted file");
        std::fs::remove_file(&path).expect("remove the planted file");
        assert_eq!(refused, Some(std::io::ErrorKind::AlreadyExists));
        assert_eq!(kept, b"planted");
    }

    #[test]
    fn nothing_is_recorded_until_init() {
        assert!(RECORDER.get().is_none());
    }

    #[test]
    fn queue_stats_wait_for_init_and_reach_the_log_in_the_kits_format() {
        record_queue_stats(2, bench::QueueKind::Reply, 65_536, 3);
        assert!(RECORDER.get().is_none());

        let path = temp_log("queue");
        let recorder = Recorder::open(&path).expect("open the log");
        recorder.write(
            7,
            &Event::QueueStats {
                pane: 2,
                kind: bench::QueueKind::Events,
                high_water: 4096,
                dropped: 1,
            },
        );
        recorder.flush();
        let text = std::fs::read_to_string(&path).expect("read the log");
        std::fs::remove_file(&path).expect("remove the log");
        // The flush appends the `lockhist` lines after every event.
        assert_eq!(
            text.lines().nth(1),
            Some("queue t=7 pane=2 kind=events hwm=4096 dropped=1"),
            "{text:?}"
        );
    }
}
