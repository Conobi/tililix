//! Allocation counts of `classify_typed_text`: none when clean, at most one block of at
//! most the text's length when dirty or pasted.

use tililix_engine::input::classify_typed_text;

#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

/// Blocks and bytes allocated by `f`, the least over five windows: the libtest thread can
/// only add allocations to a window, never remove them.
fn least(f: impl Fn()) -> (u64, u64) {
    let mut best = (u64::MAX, u64::MAX);
    for _ in 0..5 {
        let before = dhat::HeapStats::get();
        f();
        let after = dhat::HeapStats::get();
        best.0 = best.0.min(after.total_blocks - before.total_blocks);
        best.1 = best.1.min(after.total_bytes - before.total_bytes);
    }
    best
}

fn classify_typed_text_allocation_counts() {
    let _profiler = dhat::Profiler::builder().testing().build();
    let clean = "日本語 commit text ".repeat(50);
    let dirty = format!("日本語\u{85} commit {}", "text ".repeat(50));
    let only_controls = "\u{1b}\u{7f}".repeat(100);
    let paste_clean = "line one\nline two".to_owned();
    let paste_dirty = "\u{1b}[31m red\nline".to_owned();

    let (blocks, _) = least(|| {
        std::hint::black_box(classify_typed_text(std::hint::black_box(&clean)));
    });
    assert_eq!(blocks, 0, "a clean commit allocated");

    let (blocks, bytes) = least(|| {
        std::hint::black_box(classify_typed_text(std::hint::black_box(&dirty)));
    });
    assert_eq!(blocks, 1, "a dirty commit allocates exactly once");
    assert!(
        bytes <= dirty.len() as u64,
        "{bytes} bytes for {} of text",
        dirty.len()
    );

    let (blocks, bytes) = least(|| {
        std::hint::black_box(classify_typed_text(std::hint::black_box(&only_controls)));
    });
    assert_eq!(blocks, 1);
    assert!(bytes <= only_controls.len() as u64);

    let (blocks, _) = least(|| {
        std::hint::black_box(classify_typed_text(std::hint::black_box(&paste_clean)));
    });
    assert_eq!(blocks, 0, "a plain paste allocated");

    let (blocks, bytes) = least(|| {
        std::hint::black_box(classify_typed_text(std::hint::black_box(&paste_dirty)));
    });
    assert!(blocks <= 1, "a dirty paste allocated {blocks} blocks");
    assert!(bytes <= paste_dirty.len() as u64);
}

/// Runs the test on the main thread: nothing else in the process allocates while dhat counts.
fn main() {
    classify_typed_text_allocation_counts();
}
