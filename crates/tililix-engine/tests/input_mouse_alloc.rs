//! The mouse encoder and alternate scroll never touch the heap.

use tililix_engine::input::mouse::{
    alternate_scroll, encode_mouse, AltScrollModes, MouseButton, MouseEvent, MouseFormat,
    MouseGeometry, MouseKind, MouseModes, MouseState, MouseTracking,
};
use tililix_engine::input::Mods;

#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

fn blocks() -> u64 {
    dhat::HeapStats::get().total_blocks
}

fn fifty_thousand_encodes_and_scrolls_allocate_nothing() {
    let _profiler = dhat::Profiler::builder().testing().build();
    let geometry = MouseGeometry::new(640, 384, 8, 16).expect("non-zero cells");
    let mut state = MouseState::default();
    let formats = [
        MouseFormat::X10,
        MouseFormat::Utf8,
        MouseFormat::Sgr,
        MouseFormat::Urxvt,
        MouseFormat::SgrPixels,
    ];
    let scroll = AltScrollModes {
        alternate_screen: true,
        mouse_tracking: false,
        alternate_scroll: true,
        cursor_keys_application: false,
    };
    let before = blocks();
    let mut bytes = 0_usize;
    for i in 0..50_000_u32 {
        let kind = match i % 3 {
            0 => MouseKind::Press(MouseButton::Left),
            1 => MouseKind::Motion(Some(MouseButton::Left)),
            _ => MouseKind::Release(MouseButton::Left),
        };
        let event = MouseEvent {
            kind,
            mods: Mods::SHIFT,
            x: (i % 700) as f32,
            y: (i % 400) as f32,
        };
        let modes = MouseModes {
            tracking: MouseTracking::Any,
            format: formats[(i % 5) as usize],
        };
        bytes += encode_mouse(&event, modes, geometry, &mut state).len();
        bytes += alternate_scroll(i as i32, scroll).map_or(0, |b| b.as_slice().len());
    }
    assert!(bytes > 0);
    assert_eq!(blocks() - before, 0);
}

/// Runs the test on the main thread: nothing else in the process allocates while dhat counts.
fn main() {
    fifty_thousand_encodes_and_scrolls_allocate_nothing();
}
