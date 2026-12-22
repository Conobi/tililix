//! Cost of the engine's history maintenance with stored history filling toward its byte cap: the
//! evidence the old compression cost test gave for libghostty, for the engine.
//!
//! Run: `cargo test --release -p tililix-term --test stored_cost -- --ignored --nocapture --test-threads=1`

mod perf_term;

use std::time::Instant;

use perf_term::{feed_chunked, mib, status_kib, Usage};
use tililix_engine::storage::batch::{MaintainBudget, WorkRemaining};
use tililix_term::term::{Term, TermConfig};

/// `seq` lines fed in all; the engine's stored cap is 1 GiB, which compressed `seq` text may not reach.
const LINES: usize = 30_000_000;

#[test]
#[ignore = "measurement; run explicitly in release"]
fn maintenance_cost_over_a_full_stored_history() {
    let mut term = Term::new(TermConfig {
        scrollback_lines: usize::MAX,
        ..TermConfig::test(24, 80)
    })
    .expect("term");
    let (cpu, wall) = (Usage::this_thread(), Instant::now());
    feed_chunked(&mut term, (1..=LINES).map(|n| format!("{n}\r\n")));
    let fed = Usage::this_thread().since(cpu);
    let feed_wall = wall.elapsed();

    let (cpu, wall, mut passes) = (Usage::this_thread(), Instant::now(), 0u32);
    while term.work_remaining() != WorkRemaining::NONE && passes < 1_000_000 {
        term.engine_mut().maintain(MaintainBudget::IDLE);
        passes += 1;
    }
    let drained = Usage::this_thread().since(cpu);
    let usage = term.engine().screens().usage();
    println!(
        "fed {LINES} seq lines: {} history lines kept, stored {:.1} MiB of {:.1} MiB raw text, {} blocks ({} raw)",
        usage.lines,
        usage.stored_bytes as f64 / (1 << 20) as f64,
        usage.raw_text_bytes as f64 / (1 << 20) as f64,
        usage.sealed_blocks,
        usage.raw_blocks
    );
    println!(
        "  feed + busy maintenance: {:.0} ms wall, CPU {fed}",
        feed_wall.as_secs_f64() * 1e3
    );
    println!(
        "  idle drain: {passes} passes, {:.0} ms wall, CPU {drained}",
        wall.elapsed().as_secs_f64() * 1e3
    );
    println!(
        "  VmRSS {:.0} MiB, VmHWM {:.0} MiB",
        mib(status_kib("VmRSS")),
        mib(status_kib("VmHWM"))
    );
}
