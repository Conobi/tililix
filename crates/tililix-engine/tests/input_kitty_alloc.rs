//! `encode_key` on the Kitty path allocates nothing: the output is an inline buffer.

use tililix_engine::input::{encode_key, Key, KeyEvent, KeyModes, KeyText, KittyFlags, Mods};

#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

fn modes(flags: u8) -> KeyModes {
    KeyModes {
        kitty: KittyFlags::from_bits_truncate(flags),
        ..KeyModes::ALL_OFF
    }
}

fn kitty_encode_allocates_nothing() {
    let _profiler = dhat::Profiler::builder().testing().build();
    let text = KeyText::new("héllo 日本").expect("no control scalar");
    let one = KeyText::new("é").expect("no control scalar");
    let events = [
        KeyEvent::new(Key::ArrowUp),
        KeyEvent {
            mods: Mods::CTRL | Mods::ALT,
            unshifted: Some('c'),
            ..KeyEvent::new(Key::KeyC)
        },
        KeyEvent {
            text,
            ..KeyEvent::new(Key::Unidentified)
        },
        KeyEvent {
            mods: Mods::SHIFT,
            text: one,
            unshifted: Some('e'),
            ..KeyEvent::new(Key::KeyE)
        },
        KeyEvent::new(Key::ShiftLeft),
        KeyEvent::new(Key::F5),
    ];
    // The Kitty path really runs: Ctrl+Alt+C is a sequence, not the legacy byte.
    let probe = encode_key(&events[1], &modes(1)).expect("short text");
    assert_eq!(probe.as_slice(), b"\x1b[99;7u");

    let mut least = u64::MAX;
    for _ in 0..5 {
        let before = dhat::HeapStats::get().total_blocks;
        for event in &events {
            for flags in [1u8, 3, 8, 24, 31] {
                let bytes = encode_key(event, &modes(flags)).expect("short text");
                std::hint::black_box(bytes);
            }
        }
        least = least.min(dhat::HeapStats::get().total_blocks - before);
    }
    assert_eq!(least, 0, "the Kitty encoder allocated");
}

/// Runs the test on the main thread: nothing else in the process allocates while dhat counts.
fn main() {
    kitty_encode_allocates_nothing();
}
