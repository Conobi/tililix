//! What an idle maintainer holds on the heap: nothing is reserved before it is needed.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use tililix_term::maintainer::{wait_until, Event, Maintainer};
use tililix_term::shared::TerminalShared;
use tililix_term::term::{Term, TermConfig};

/// Counts the live heap bytes and the allocations made.
struct Counting;

static LIVE: AtomicUsize = AtomicUsize::new(0);

// SAFETY: forwards to the system allocator, only adding counters.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        LIVE.fetch_add(layout.size(), Ordering::Relaxed);
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size(), Ordering::Relaxed);
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new: usize) -> *mut u8 {
        LIVE.fetch_add(new, Ordering::Relaxed);
        LIVE.fetch_sub(layout.size(), Ordering::Relaxed);
        unsafe { System.realloc(ptr, layout, new) }
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

#[test]
fn an_idle_maintainer_holds_next_to_nothing_on_the_heap() {
    const PANES: usize = 50;
    let terms: Vec<Arc<TerminalShared>> = (0..PANES)
        .map(|_| TerminalShared::new(Term::new(TermConfig::test(24, 80)).expect("term")))
        .collect();
    let before = LIVE.load(Ordering::Relaxed);
    let maintainers: Vec<Maintainer> = terms
        .iter()
        .map(|t| Maintainer::spawn(t.clone(), Box::new(|_: Event| {})).expect("maintainer"))
        .collect();
    for m in &maintainers {
        m.poke();
    }
    wait_until(
        "every idle maintainer settles",
        Duration::from_secs(30),
        || maintainers.iter().all(Maintainer::settled),
    );
    let each = (LIVE.load(Ordering::Relaxed).saturating_sub(before)) / PANES;
    println!("idle maintainer heap: {each} bytes each");
    assert!(each <= 16 * 1024, "an idle maintainer holds {each} bytes");
}
