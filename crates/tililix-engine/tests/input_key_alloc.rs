//! `encode_key` allocates nothing: the output is an inline buffer.

use tililix_engine::input::{encode_key, Key, KeyEvent, KeyModes, KeyText, Mods};

#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

fn encode_key_allocates_nothing() {
    let _profiler = dhat::Profiler::builder().testing().build();
    let text = KeyText::new("héllo 日本").expect("no control scalar");
    let comma = KeyText::new(",").expect("no control scalar");
    let events = [
        KeyEvent::new(Key::ArrowUp),
        KeyEvent {
            mods: Mods::CTRL | Mods::ALT,
            ..KeyEvent::new(Key::KeyC)
        },
        KeyEvent {
            text,
            ..KeyEvent::new(Key::Unidentified)
        },
        KeyEvent {
            mods: Mods::CTRL,
            text: comma,
            ..KeyEvent::new(Key::Comma)
        },
        KeyEvent {
            mods: Mods::SHIFT,
            ..KeyEvent::new(Key::F5)
        },
    ];
    let before = dhat::HeapStats::get().total_blocks;
    for event in &events {
        for modes in [KeyModes::ALL_OFF, KeyModes::TERMINAL_DEFAULT] {
            let bytes = encode_key(event, &modes).expect("short text");
            std::hint::black_box(bytes);
        }
    }
    assert_eq!(dhat::HeapStats::get().total_blocks, before);
}

/// Runs the test on the main thread: nothing else in the process allocates while dhat counts.
fn main() {
    encode_key_allocates_nothing();
}
