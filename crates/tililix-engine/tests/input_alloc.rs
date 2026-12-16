//! Allocation counts: paste allocates once, a clean classification never, a dirty one once.

use tililix_engine::input::paste;
use tililix_engine::input::{classify_typed_text, TypedText};

#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

fn blocks() -> u64 {
    dhat::HeapStats::get().total_blocks
}

fn paste_allocates_once_and_classification_only_when_it_drops_something() {
    let _profiler = dhat::Profiler::builder().testing().build();
    let text = "echo 'wörld' \x1b[201~ \u{9b}31m\n".repeat(1000);
    let clean = "日本語 plain commit text";
    let dirty = "a\x1bb\u{9b}c";

    let before = blocks();
    let bracketed = std::hint::black_box(paste::encode(&text, true));
    assert_eq!(blocks() - before, 1, "bracketed paste");

    let before = blocks();
    let plain = std::hint::black_box(paste::encode(&text, false));
    assert_eq!(blocks() - before, 1, "unbracketed paste");

    let before = blocks();
    let empty = std::hint::black_box(paste::encode("", false));
    assert_eq!(blocks() - before, 0, "empty unbracketed paste");

    let before = blocks();
    let kept = std::hint::black_box(classify_typed_text(clean));
    assert_eq!(blocks() - before, 0, "clean classification");

    let before = blocks();
    let dropped = std::hint::black_box(classify_typed_text(dirty));
    assert_eq!(blocks() - before, 1, "dirty classification");

    let before = blocks();
    let pasted = std::hint::black_box(classify_typed_text("a\nb"));
    assert_eq!(blocks() - before, 0, "the paste verdict");

    assert!(matches!(kept, TypedText::Text(_)));
    assert!(matches!(dropped, TypedText::Text(_)));
    assert_eq!(pasted, TypedText::Paste);
    assert_eq!(bracketed.capacity(), text.len() + 12);
    assert_eq!(plain.capacity(), text.len());
    assert_eq!(empty.capacity(), 0);
}

/// Runs the test on the main thread: nothing else in the process allocates while dhat counts.
fn main() {
    paste_allocates_once_and_classification_only_when_it_drops_something();
}
