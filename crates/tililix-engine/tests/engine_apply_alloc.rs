//! Steady-state allocation of the apply loop, per sequence class: nothing allocates after warm-up
//! except the reply a query must queue.
#![allow(clippy::arithmetic_side_effects, clippy::indexing_slicing)]

use tililix_engine::effects::{DrainBudget, Effects};
use tililix_engine::engine::{Engine, HostConfig, HostInfo, ViewScroll};
use tililix_engine::parser::ValidatedLimits;
use tililix_engine::storage::batch::MaintainBudget;
use tililix_engine::storage::{HistoryMode, Size};

/// The fixed table hash seed of this file's engines.
const SEED: std::num::NonZeroU64 = std::num::NonZeroU64::MIN;

#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

fn blocks(e: &mut Engine, fx: &mut Effects, bytes: &[u8]) -> u64 {
    let before = dhat::HeapStats::get().total_blocks;
    for _ in 0..8 {
        e.feed(bytes, fx);
        fx.clear();
        let n: usize = e.replies().map(<[u8]>::len).sum();
        e.consume_replies(n);
    }
    dhat::HeapStats::get().total_blocks - before
}

fn classes_allocate_nothing_after_warm_up() {
    // History off: with it on a scroll freezes rows and allocates, which the storage gates measure.
    let host = HostConfig {
        history: HistoryMode::Off,
        ..HostConfig::product_seeded(Size { rows: 24, cols: 80 }, SEED)
    };
    let mut e = Engine::new(HostInfo::new(host).expect("host"), ValidatedLimits::DEFAULT);
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    let warm = b"hello \xC3\xA9 world\r\n\x1b[1;31mx\x1b[0m\x1b[12;40H\x1b[2J\x1b[K\x1bD\x1b[?25l\x1b[?25h\x1b[?1049h\x1b[?1049l\x1b]2;t\x07\x1b[c";
    let _profiler = dhat::Profiler::builder().testing().build();
    for _ in 0..200 {
        e.feed(warm, &mut fx);
        fx.clear();
        let n: usize = e.replies().map(<[u8]>::len).sum();
        e.consume_replies(n);
    }
    let cases: [(&str, &[u8]); 9] = [
        ("CUP", b"\x1b[12;40H\x1b[1;1H\x1b[24;80H"),
        ("SGR", b"\x1b[1;38;2;1;2;3m\x1b[0m\x1b[4:3m\x1b[m"),
        ("ED", b"\x1b[2J\x1b[1J\x1b[J"),
        ("EL", b"\x1b[K\x1b[1K\x1b[2K"),
        ("IND", b"\x1bD\x1bD"),
        ("RI", b"\x1bM\x1bM"),
        (
            "text",
            b"hello world, plain ascii text with \xC3\xA9\xE2\x82\xAC",
        ),
        ("DECSET 25", b"\x1b[?25l\x1b[?25h"),
        ("alternate switch", b"\x1b[?1049h\x1b[?1049l"),
    ];
    for (name, bytes) in cases {
        let first = blocks(&mut e, &mut fx, bytes);
        let n = blocks(&mut e, &mut fx, bytes);
        println!("{name}: first pass {first} blocks, steady {n}");
        assert_eq!(n, 0, "{name} allocated {n} blocks");
    }
}

/// The first wheel tick builds the view state, and the first read of sealed history builds the view state (a jump to the top decodes no block: it moves on estimates); later
/// ticks (up, down, by pages, to either end) allocate a few small blocks and never the cache again.
fn the_wheel_allocates_its_cache_once() {
    for sealed in [false, true] {
        let mut e = Engine::new(
            HostInfo::new(HostConfig::product_seeded(
                Size { rows: 24, cols: 80 },
                SEED,
            ))
            .expect("host"),
            ValidatedLimits::DEFAULT,
        );
        let mut fx = Effects::new(DrainBudget::DEFAULT);
        let lines = b"a line of history\r\n".repeat(4_000);
        e.feed(&lines, &mut fx);
        fx.clear();
        if sealed {
            for _ in 0..10_000 {
                e.maintain(MaintainBudget::IDLE);
                if e.work_remaining().is_empty() {
                    break;
                }
            }
        }
        let hs = e
            .screens()
            .get(tililix_engine::storage::ScreenKey::Primary)
            .history_state();
        assert_eq!(
            hs.first_line < hs.sealed_end,
            sealed,
            "sealed={sealed}: the setup holds sealed history exactly when asked ({:?} .. {:?})",
            hs.first_line,
            hs.sealed_end
        );
        let _profiler = dhat::Profiler::builder().testing().build();
        let before = dhat::HeapStats::get();
        // The block cache fills on the first read of sealed history, which a jump to the top is.
        e.scroll_view(if sealed {
            ViewScroll::Top
        } else {
            ViewScroll::Lines(-1)
        });
        let first = dhat::HeapStats::get();
        let first_bytes = first.total_bytes - before.total_bytes;
        assert!(
            first.total_blocks > before.total_blocks,
            "sealed={sealed}: the first wheel builds the view state"
        );
        assert!(
            !sealed || first_bytes >= 4 << 10,
            "sealed: the first read of sealed history builds the view state (a jump to the top decodes no block: it moves on estimates) ({first_bytes} bytes)"
        );
        // Later ticks allocate a few small blocks (the stored line's text, the anchor slot), never the cache
        // again and nothing that grows with the history.
        let steps = [
            ViewScroll::Lines(-1),
            ViewScroll::Pages(-1),
            ViewScroll::Lines(5),
            ViewScroll::Pages(1),
            ViewScroll::Top,
            ViewScroll::Lines(3),
            ViewScroll::Bottom,
            ViewScroll::Lines(-1),
        ];
        let mut worst_blocks = 0;
        let mut worst_bytes = 0;
        for by in steps {
            let at = dhat::HeapStats::get();
            e.scroll_view(by);
            let now = dhat::HeapStats::get();
            // A jump to the top reads the tail counter and the totals as well: it may allocate
            // more than a tick, still a constant, never something that grows with the history.
            if matches!(by, ViewScroll::Top) {
                assert!(
                    now.total_bytes - at.total_bytes <= 64 << 10,
                    "sealed={sealed}: a jump to the top allocated {} bytes",
                    now.total_bytes - at.total_bytes
                );
                continue;
            }
            worst_blocks = worst_blocks.max(now.total_blocks - at.total_blocks);
            worst_bytes = worst_bytes.max(now.total_bytes - at.total_bytes);
        }
        println!(
            "wheel sealed={sealed}: first tick {first_bytes} bytes, later ticks at most {worst_blocks} blocks and {worst_bytes} bytes",
        );
        assert!(
            worst_blocks <= 16,
            "sealed={sealed}: a later tick allocated {worst_blocks} blocks"
        );
        assert!(
            worst_bytes <= 16 << 10,
            "sealed={sealed}: a later tick allocated {worst_bytes} bytes"
        );
    }
}

/// Runs the tests on the main thread: nothing else in the process allocates while dhat counts.
fn main() {
    classes_allocate_nothing_after_warm_up();
    the_wheel_allocates_its_cache_once();
}
