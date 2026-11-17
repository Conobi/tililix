//! Cost of idle scrollback compression under the terminal lock: a pass over about
//! 1 GiB of logical history (1.6 million 80-column lines), first one step per fire (the
//! hold of a single step), then batched as the pane's timer runs it (steps per fire,
//! wakeups per pass), a second pass after a newline (an Enter at a full prompt), and the
//! price of a draw snapshot, a read and a resize over compressed history. CPU time per
//! pass, wall time per hold; printed as evidence, no pass/fail gate on the cost. A second
//! test fills a stored-cap terminal with `seq`-shaped lines and reports the lines kept, the
//! compression ratio, the address space held and the memory peak of a whole-history search fill
//! and copy and of a resize.
//!
//! Run: `cargo test --release -p tililix-term --test compression_cost -- --ignored --nocapture --test-threads=1`

mod perf_common;

use std::time::{Duration, Instant};

use perf_common::{mib, status_kib, Usage};
use tililix_core::bench::LockSite;
use tililix_term::compression::may_step_again;
use tililix_term::shared::{TerminalShared, TryLock};
use tililix_vt::reader::RowText;
use tililix_vt::{CompressionStep, Terminal};

/// About 1 GiB of logical page memory at 80 columns (1M lines is about 650 MB).
const LINES: usize = 1_600_000;

fn loaded() -> Terminal {
    let mut term = Terminal::new(24, 80, 0).expect("terminal");
    perf_common::feed_chunked(
        &mut term,
        (0..LINES).map(|n| format!("line {n:07}: the quick brown fox jumps over the lazy dog\r\n")),
    );
    term
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1e3
}

/// Holds of every fire of one pass.
struct Pass {
    holds: Vec<Duration>,
    steps: u32,
    wall: Duration,
}

/// Runs fires until COMPLETE; a fire runs one step, or a batch under the pane's budget.
fn run_pass(shared: &TerminalShared, batched: bool) -> Pass {
    let started = Instant::now();
    let (mut holds, mut steps) = (Vec::new(), 0u32);
    loop {
        let out = shared.try_with_terminal_idle(|t| {
            let began = Instant::now();
            let mut n = 0u32;
            loop {
                let step = t.compress_step();
                n += 1;
                if step != CompressionStep::Pending
                    || !batched
                    || !may_step_again(began.elapsed(), n)
                {
                    return (step, n, began.elapsed());
                }
            }
        });
        let TryLock::Done((step, n, hold)) = out else {
            panic!("the terminal was not free: {out:?}");
        };
        holds.push(hold);
        steps += n;
        assert_ne!(step, CompressionStep::Unsupported, "unsupported");
        if step == CompressionStep::Complete {
            break;
        }
        assert!(holds.len() < 2_000_000, "a pass that never ends");
    }
    Pass {
        holds,
        steps,
        wall: started.elapsed(),
    }
}

fn report(label: &str, pass: &mut Pass) {
    pass.holds.sort();
    let n = pass.holds.len();
    let total: Duration = pass.holds.iter().sum();
    println!(
        "{label}: {} fires, {} steps ({:.1} steps per fire), {:.0} ms wall; hold per fire: mean {:.3} ms, p99 {:.3} ms, max {:.3} ms",
        n,
        pass.steps,
        f64::from(pass.steps) / n as f64,
        ms(pass.wall),
        ms(total) / n as f64,
        ms(pass.holds[n * 99 / 100]),
        ms(*pass.holds.last().expect("a fire"))
    );
}

#[test]
#[ignore = "measurement; run explicitly in release"]
fn compression_cost_over_a_gigabyte_of_history() {
    // Pass 1, one step per fire: the hold of a single step.
    let shared = TerminalShared::new(loaded());
    let before = shared
        .with_terminal(LockSite::Other, |t| t.memory_usage())
        .expect("lock");
    println!(
        "{LINES} lines: {} pages, resident {:.1} MiB",
        before.pages,
        before.resident_bytes as f64 / (1 << 20) as f64
    );
    let cpu = Usage::this_thread();
    let mut single = run_pass(&shared, false);
    println!("single-step pass CPU: {}", Usage::this_thread().since(cpu));
    report("one step per fire", &mut single);
    let p99_step = single.holds[single.holds.len() * 99 / 100];
    let after = shared
        .with_terminal(LockSite::Other, |t| t.memory_usage())
        .expect("lock");
    println!(
        "  resident {:.1} MiB -> {:.1} MiB ({:.0}%), {} of {} pages compressed",
        before.resident_bytes as f64 / (1 << 20) as f64,
        after.resident_bytes as f64 / (1 << 20) as f64,
        after.resident_bytes as f64 * 100.0 / before.resident_bytes as f64,
        after.compressed_pages,
        after.pages
    );
    assert!(after.compressed_pages > 0 && after.resident_bytes < before.resident_bytes);
    drop(shared);

    // Pass 2, batched as the pane's timer runs it, on a fresh identical terminal.
    let shared = TerminalShared::new(loaded());
    let cpu = Usage::this_thread();
    let mut batched = run_pass(&shared, true);
    println!("batched pass CPU: {}", Usage::this_thread().since(cpu));
    report("batched", &mut batched);
    println!(
        "  wakeups per pass: {} batched against {} unbatched (one step per fire)",
        batched.holds.len(),
        single.holds.len()
    );

    // An Enter at a full-height prompt moves the token: a pass over already compressed history.
    shared
        .with_terminal(LockSite::Other, |t| t.feed(b"\r\n"))
        .expect("lock");
    let mut again = run_pass(&shared, true);
    report(
        "pass after a newline (compressed history, skip-only steps)",
        &mut again,
    );
    println!(
        "  wakeups: {} batched against {} unbatched",
        again.holds.len(),
        again.steps
    );

    // A draw after scrolling into compressed history decodes the newly visible pages.
    let scroll = Instant::now();
    let snap_ms = shared
        .with_terminal(LockSite::Other, |t| {
            t.scroll_viewport_to_row(0);
            let snap_start = Instant::now();
            let _snapshot = t.snapshot();
            ms(snap_start.elapsed())
        })
        .expect("lock");
    println!(
        "scroll to the top + snapshot of the viewport: {:.2} ms (snapshot alone {snap_ms:.2} ms)",
        ms(scroll.elapsed())
    );
    shared
        .with_terminal(LockSite::Other, |t| t.scroll_viewport_delta(isize::MAX / 2))
        .expect("lock");

    // Reading compressed history decodes every page it touches; mid-history rows are still packed.
    let mut out = RowText::new();
    let packed = shared
        .with_terminal(LockSite::Other, |t| t.memory_usage())
        .expect("lock");
    let cold = Instant::now();
    shared
        .with_terminal(LockSite::Other, |t| t.read_rows(500_000..520_000, &mut out))
        .expect("lock")
        .expect("rows");
    let cold = cold.elapsed();
    let read = shared
        .with_terminal(LockSite::Other, |t| t.memory_usage())
        .expect("lock");
    let restored = packed
        .compressed_pages
        .saturating_sub(read.compressed_pages)
        .max(1);
    let warm = Instant::now();
    shared
        .with_terminal(LockSite::Other, |t| t.read_rows(500_000..520_000, &mut out))
        .expect("lock")
        .expect("rows");
    println!(
        "read 20000 old rows: first {:.1} ms (decoded {restored} pages: {:.3} ms per page), second {:.1} ms",
        ms(cold),
        ms(cold) / restored as f64,
        ms(warm.elapsed())
    );

    // Resizing restores all history before reflowing it.
    let resize = Instant::now();
    shared
        .with_terminal(LockSite::Other, |t| t.resize(24, 100))
        .expect("lock")
        .expect("resize");
    let resize = resize.elapsed();
    let resized = shared
        .with_terminal(LockSite::Other, |t| t.memory_usage())
        .expect("lock");
    println!(
        "resize 80 -> 100 columns over compressed history: {:.0} ms, resident {:.1} MiB afterwards",
        ms(resize),
        resized.resident_bytes as f64 / (1 << 20) as f64
    );

    assert!(
        p99_step <= Duration::from_millis(2),
        "STOP: p99 step hold {:.3} ms is over 2 ms; ask the owner about a worker thread",
        ms(p99_step)
    );
}

fn mappings() -> usize {
    std::fs::read_to_string("/proc/self/maps").map_or(0, |m| m.lines().count())
}

/// Resets the process's peak RSS (`VmHWM`) to its current value.
fn reset_peak() {
    std::fs::write("/proc/self/clear_refs", "5").expect("clear_refs is writable");
}

fn drain(term: &mut Terminal) {
    perf_common::drain_compression(term, 4_000_000);
}

/// Reads the whole history in consecutive 4,096-row chunks, as a fill of the search copy would. The note
/// gives the total, the slowest chunk, the mean, and the first and last tenth of the chunks:
/// a read that costs the same everywhere in the history has equal tenths.
fn whole_read_note(term: &Terminal) -> String {
    let (total, mut out) = (term.total_rows(), RowText::new());
    let chunks = total.div_ceil(4_096);
    let (mut slowest, mut sum) = (Duration::ZERO, Duration::ZERO);
    let (mut first_tenth, mut last_tenth) = (Duration::ZERO, Duration::ZERO);
    for chunk in 0..chunks {
        let (y, end) = (chunk * 4_096, ((chunk + 1) * 4_096).min(total));
        let began = Instant::now();
        term.read_rows(y..end, &mut out).expect("rows in range");
        let took = began.elapsed();
        slowest = slowest.max(took);
        sum += took;
        if chunk < chunks / 10 {
            first_tenth += took;
        } else if chunk >= chunks - chunks / 10 {
            last_tenth += took;
        }
    }
    format!(
        ", {chunks} chunks in {:.1} s, slowest {:.1} ms, mean {:.2} ms, first tenth {:.2} s, last tenth {:.2} s",
        sum.as_secs_f64(),
        ms(slowest),
        ms(sum / chunks.max(1) as u32),
        first_tenth.as_secs_f64(),
        last_tenth.as_secs_f64()
    )
}

/// Peak RSS above the pre-operation RSS, wall time and compressed pages around `op`.
fn measure_peak(label: &str, term: &mut Terminal, op: impl FnOnce(&mut Terminal) -> String) {
    let before = term.memory_usage();
    reset_peak();
    let rss = status_kib("VmRSS");
    let began = Instant::now();
    let note = op(term);
    let wall = began.elapsed();
    let after = term.memory_usage();
    println!(
        "{label}: peak {:.1} MiB above the {:.0} MiB RSS before, {:.0} ms, compressed pages {} -> {} of {} -> {}{note}",
        mib(status_kib("VmHWM").saturating_sub(rss)),
        mib(rss),
        ms(wall),
        before.compressed_pages,
        after.compressed_pages,
        before.pages,
        after.pages
    );
}

#[test]
#[ignore = "measurement; run explicitly in release"]
fn stored_cap_cost_over_a_full_cap() {
    // Feed `seq` output through a zero-scrollback (stored, 1 GiB, 64 MiB budget) terminal until
    // the cap bites.
    let mut term = Terminal::new(24, 80, 0).expect("terminal");
    let (cpu, wall) = (Usage::this_thread(), Instant::now());
    let (mut n, mut best, mut flat) = (0usize, 0u64, 0u32);
    let mut chunk = String::with_capacity(5 << 20);
    while n < 30_000_000 && flat < 3 {
        chunk.clear();
        while chunk.len() < (4 << 20) {
            n += 1;
            chunk.push_str(&format!("{n}\r\n"));
        }
        term.feed(chunk.as_bytes());
        let rows = term.scrollback_rows();
        if rows > best {
            best = rows;
            flat = 0;
        } else {
            flat += 1;
        }
    }
    let feed_wall = wall.elapsed();
    let fed = Usage::this_thread().since(cpu);
    let usage = term.memory_usage();
    println!(
        "fed {n} seq lines: {} history rows kept ({}), stored {:.1} MiB, resident {:.1} MiB, {} of {} pages compressed",
        term.scrollback_rows(),
        if flat >= 3 { "the cap bit" } else { "the cap did not bite" },
        usage.stored_bytes as f64 / (1 << 20) as f64,
        usage.resident_bytes as f64 / (1 << 20) as f64,
        usage.compressed_pages,
        usage.pages
    );
    println!(
        "  logical {:.1} MiB against stored {:.1} MiB: ratio {:.1}; feed {:.0} ms wall, CPU {fed}",
        (usage.pages * (400 << 10)) as f64 / (1 << 20) as f64,
        usage.stored_bytes as f64 / (1 << 20) as f64,
        (usage.pages * (400 << 10)) as f64 / usage.stored_bytes.max(1) as f64,
        ms(feed_wall)
    );
    drain(&mut term);
    println!(
        "after a pass: VmSize {:.0} MiB, VmRSS {:.0} MiB, VmHWM {:.0} MiB, {} mappings",
        mib(status_kib("VmSize")),
        mib(status_kib("VmRSS")),
        mib(status_kib("VmHWM")),
        mappings()
    );

    measure_peak("search fill (every chunk)", &mut term, |t| {
        whole_read_note(t)
    });
    measure_peak("copy (the same read again)", &mut term, |t| {
        whole_read_note(t)
    });
    measure_peak("resize 80 -> 100 columns", &mut term, |t| {
        t.resize(24, 100).expect("resize");
        String::new()
    });
    measure_peak("resize 100 -> 80 columns", &mut term, |t| {
        t.resize(24, 80).expect("resize");
        String::new()
    });
}
