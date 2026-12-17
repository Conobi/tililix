//! A fuzz-found byte stream: selective erases on protected rows holding wide characters, inside a scroll region,
//! once left a spacer head where the engine's invariants forbid one. The screen must stay consistent.

use tililix_engine::engine::rig::Rig;

#[test]
fn selective_erase_over_protected_wide_text_in_a_scroll_region_keeps_the_screen_consistent() {
    let bytes: Vec<u8> = vec![
        27, 91, 52, 108, 27, 91, 63, 54, 57, 108, 27, 91, 48, 109, 27, 91, 63, 54, 57, 108, 27, 91,
        51, 68, 27, 91, 52, 108, 27, 91, 51, 65, 27, 91, 55, 109, 27, 91, 55, 109, 27, 91, 49, 34,
        113, 27, 55, 209, 27, 91, 63, 50, 75, 228, 184, 150, 27, 55, 27, 91, 55, 109, 27, 91, 63,
        55, 104, 27, 91, 51, 66, 101, 204, 129, 27, 40, 66, 27, 91, 48, 109, 228, 184, 150, 27, 69,
        27, 91, 52, 52, 109, 97, 27, 91, 63, 54, 57, 104, 27, 91, 50, 59, 51, 72, 27, 91, 74, 27,
        91, 51, 59, 53, 114, 240, 159, 145, 168, 226, 128, 141, 240, 159, 145, 169, 205, 27, 91,
        63, 50, 75, 27, 91, 51, 59, 53, 114, 27, 91, 74, 27, 91, 54, 53, 53, 51, 53, 76, 135, 14,
        27, 91, 63, 50, 75, 27, 40, 66, 27, 91, 72, 27, 91, 63, 50, 75, 27, 77, 97, 97, 97, 97, 97,
        97, 97, 97, 97,
    ];
    let mut whole = Rig::new(2, 5);
    whole.set_history(false);
    whole.feed(&bytes);
    assert_eq!(whole.invariants(), Ok(()));
}
