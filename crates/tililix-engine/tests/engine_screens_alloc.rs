//! After a warm-up, alternate toggles, prompt marks, Kitty flag operations and DECSC/DECRC allocate nothing,
//! with history off; each reply costs at most two blocks, all of them the reply queue's own formatting.

use tililix_engine::engine::rig::Rig;

#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

const ROUNDS: u64 = 500;

/// Blocks allocated while feeding `program` `ROUNDS` times after a warm-up.
fn blocks_per_run(program: &[u8]) -> u64 {
    let mut rig = Rig::new(24, 80);
    rig.set_history(false);
    for _ in 0..200 {
        rig.feed(program);
        rig.discard_replies();
    }
    let before = dhat::HeapStats::get().total_blocks;
    for _ in 0..ROUNDS {
        rig.feed(program);
        rig.discard_replies();
    }
    dhat::HeapStats::get().total_blocks - before
}

fn steady_state_screen_toggles_and_prompt_marks_do_not_allocate() {
    let program =
        b"\x1b[?1049h\x1b[2;2Hx\x1b7\x1b8\x1b[?1049l\x1b]133;A\x07$ \x1b]133;B\x07\x1b]133;C\x07\
                    \x1b[>1u\x1b[<u\x1b[=1;1u";
    assert_eq!(
        blocks_per_run(program),
        0,
        "allocations while toggling screens and marking prompts"
    );
}

fn a_reply_costs_at_most_two_blocks() {
    // Five requests; `18t` and `$p` take two blocks each, the others one: the queue's own formatting.
    let program = b"\x1b[6n\x1b[5n\x1b[18t\x1b[?996n\x1b[?2026$p";
    let blocks = blocks_per_run(program);
    assert!(
        blocks <= 2 * 5 * ROUNDS,
        "{blocks} blocks for {} replies",
        5 * ROUNDS
    );
}

/// Runs the tests on the main thread: nothing else in the process allocates while dhat counts.
fn main() {
    let _profiler = dhat::Profiler::builder().testing().build();
    steady_state_screen_toggles_and_prompt_marks_do_not_allocate();
    a_reply_costs_at_most_two_blocks();
}
