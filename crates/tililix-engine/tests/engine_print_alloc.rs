//! A warmed-up engine allocates nothing while it prints, edits and scrolls (history off: the freezer allocates
//! by design). Key mutation: a per-call `Vec` or `String` on the print, erase, edit or scroll path.

#![allow(clippy::arithmetic_side_effects, clippy::indexing_slicing)]

use tililix_engine::engine::rig::Rig;

#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

fn shapes() -> Vec<(&'static str, Vec<u8>)> {
    let mut ascii = Vec::new();
    for i in 0..400 {
        ascii.extend_from_slice(
            format!("line {i} of plain text that is long enough to wrap around once or twice\r\n")
                .as_bytes(),
        );
    }
    let mut sgr = Vec::new();
    for i in 0..400 {
        sgr.extend_from_slice(
            format!(
                "\x1b[3{};4{}mred \x1b[1;4mbold\x1b[0m plain\r\n",
                i % 8,
                (i + 3) % 8
            )
            .as_bytes(),
        );
    }
    let mut wide = Vec::new();
    for _ in 0..400 {
        wide.extend_from_slice("世界 abc 世界世界 xyz\r\n".as_bytes());
    }
    let mut region = b"\x1b[5;18r".to_vec();
    for i in 0..400 {
        region.extend_from_slice(format!("\x1b[5;1Hrow {i}\x1b[3L\x1b[2M\x1b[S\x1b[T\x1b[10;3H\x1b[4@\x1b[2P\x1b[3X\x1b[K\r\n").as_bytes());
    }
    let mut erase = Vec::new();
    for i in 0..400 {
        erase.extend_from_slice(
            format!(
                "\x1b[4{}m\x1b[2J\x1b[H text {i}\x1b[1J\x1b[0K\x1b[0m",
                i % 8
            )
            .as_bytes(),
        );
    }
    vec![
        ("ascii", ascii),
        ("sgr", sgr),
        ("wide", wide),
        ("region", region),
        ("erase", erase),
    ]
}

fn apply_allocates_nothing_steady_state() {
    let mut rig = Rig::new(24, 80);
    rig.set_history(false);
    let shapes = shapes();
    for (_, bytes) in &shapes {
        rig.feed(bytes);
        rig.feed(bytes);
    }
    let _profiler = dhat::Profiler::builder().testing().build();
    for (name, bytes) in &shapes {
        let before = dhat::HeapStats::get().total_blocks;
        rig.feed(bytes);
        let after = dhat::HeapStats::get().total_blocks;
        assert_eq!(
            after,
            before,
            "{name}: {} allocations while feeding {} bytes",
            after - before,
            bytes.len()
        );
    }
}

/// Runs the test on the main thread: nothing else in the process allocates while dhat counts.
fn main() {
    apply_allocates_nothing_steady_state();
}
