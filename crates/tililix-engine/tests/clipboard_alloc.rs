//! A commit hands the host the winning text with at most one copy of it.

mod clipboard_support;

use clipboard_support::{b64, Machine};
use tililix_engine::clipboard::ReadPolicy;
use tililix_engine::parser::{StreamEvent, StreamKind, Terminator};

#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

fn total() -> u64 {
    dhat::HeapStats::get().total_bytes
}

fn a_commit_copies_the_winning_text_at_most_once() {
    let _profiler = dhat::Profiler::builder().testing().build();
    // 1 MiB + 1 bytes: a length that is 1 mod 3 ends its base64 in `==`, so the decoder has
    // nothing left to emit when the string ends and no growth hides in the measurement.
    let n = 1024 * 1024 + 1;
    let text = "a".repeat(n);
    let payload = b64(text.as_bytes());
    let slack = 4_096_u64;

    let mut m = Machine::new(true, ReadPolicy::Deny);
    m.host.writes.reserve(4);
    m.host.replies.reserve(4);
    let osc52 = format!("c;{payload}");
    m.event(StreamEvent::Begin(StreamKind::Osc52));
    m.event(StreamEvent::Data(osc52.as_bytes()));
    let before = total();
    m.event(StreamEvent::End(Terminator::Bel));
    let used = total() - before;
    assert!(
        used < slack,
        "OSC 52 turns its buffer into the text without a copy: {used}"
    );
    assert_eq!(m.host.writes.len(), 1);

    let mut m = Machine::new(true, ReadPolicy::Deny);
    m.host.writes.reserve(4);
    m.host.replies.reserve(4);
    m.k5522("type=write:id=t", None);
    let packet = format!("type=wdata:mime={};{payload}", b64(b"text/plain"));
    m.event(StreamEvent::Begin(StreamKind::Osc5522));
    m.event(StreamEvent::Data(packet.as_bytes()));
    m.event(StreamEvent::End(Terminator::St));
    m.event(StreamEvent::Begin(StreamKind::Osc5522));
    m.event(StreamEvent::Data(b"type=wdata"));
    let before = total();
    m.event(StreamEvent::End(Terminator::St));
    let used = total() - before;
    let n = u64::try_from(n).expect("fits");
    assert!(
        used >= n && used < n + slack,
        "one copy of the text, no more: {used} for {n}"
    );
    assert_eq!(m.host.writes.len(), 1);
}

/// Runs the test on the main thread: nothing else in the process allocates while dhat counts.
fn main() {
    a_commit_copies_the_winning_text_at_most_once();
}
