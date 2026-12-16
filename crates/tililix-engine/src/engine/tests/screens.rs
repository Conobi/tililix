//! Alternate screen switching: what each mode saves, clears, copies and frees.

use crate::engine::rig::Rig;
use crate::engine::screens::{switch_mode, Alt};
use crate::storage::{LinkId, ScreenKey};

fn enter(rig: &mut Rig, mode: Alt, on: bool) {
    rig.with_screens(|term, screens, hook| switch_mode(term, screens, hook, mode, on));
}

#[test]
fn mode_1049_saves_the_cursor_clears_the_alternate_and_restores_on_reset() {
    // Key mutation: 1049 set on the alternate screen skips the save.
    let mut rig = Rig::new(4, 10);
    rig.feed(b"\x1b[3;4Hmain\x1b[3;4H");
    enter(&mut rig, Alt::SaveClear, true);
    assert_eq!(rig.screen_key(), ScreenKey::Alternate);
    assert_eq!(rig.term().screen_state().cursor.row, 2);
    assert!(rig
        .rows_text_on(ScreenKey::Alternate)
        .iter()
        .all(|r| r.trim().is_empty()));
    rig.feed(b"\x1b[1;1Halt");
    enter(&mut rig, Alt::SaveClear, false);
    assert_eq!(rig.screen_key(), ScreenKey::Primary);
    assert_eq!(
        (
            rig.term().screen_state().cursor.row,
            rig.term().screen_state().cursor.col
        ),
        (2, 3)
    );
    assert!(rig.rows_text_on(ScreenKey::Primary)[2].contains("main"));
}

#[test]
fn mode_1049_set_on_the_alternate_screen_saves_and_clears_it_again() {
    let mut rig = Rig::new(4, 10);
    enter(&mut rig, Alt::SaveClear, true);
    rig.feed(b"\x1b[2;2Hxx");
    enter(&mut rig, Alt::SaveClear, true);
    assert_eq!(rig.screen_key(), ScreenKey::Alternate);
    assert!(rig
        .rows_text_on(ScreenKey::Alternate)
        .iter()
        .all(|r| r.trim().is_empty()));
    let saved = rig
        .term()
        .state(ScreenKey::Alternate)
        .saved
        .expect("the second set saved the alternate cursor");
    assert_eq!((saved.cursor.row, saved.cursor.col), (1, 3));
    rig.feed(b"\x1b[4;4H");
    enter(&mut rig, Alt::SaveClear, false);
    assert_eq!(
        (
            rig.term().screen_state().cursor.row,
            rig.term().screen_state().cursor.col
        ),
        (0, 0),
        "the primary cursor saved by the first set"
    );
}

#[test]
fn mode_1049_reset_on_the_primary_screen_restores_the_saved_cursor() {
    let mut rig = Rig::new(4, 10);
    rig.feed(b"\x1b[2;3H\x1b7\x1b[4;9H");
    enter(&mut rig, Alt::SaveClear, false);
    assert_eq!(rig.screen_key(), ScreenKey::Primary);
    assert_eq!(
        (
            rig.term().screen_state().cursor.row,
            rig.term().screen_state().cursor.col
        ),
        (1, 2)
    );
}

#[test]
fn mode_47_neither_saves_nor_clears() {
    let mut rig = Rig::new(4, 10);
    enter(&mut rig, Alt::Plain, true);
    rig.feed(b"keep");
    enter(&mut rig, Alt::Plain, false);
    enter(&mut rig, Alt::Plain, true);
    assert!(rig.rows_text_on(ScreenKey::Alternate)[0].starts_with("keep"));
}

#[test]
fn mode_1047_clears_the_alternate_only_when_leaving_it() {
    let mut rig = Rig::new(4, 10);
    enter(&mut rig, Alt::Clear, false);
    assert_eq!(
        rig.hook().screen_erases,
        0,
        "reset on the primary clears nothing"
    );
    enter(&mut rig, Alt::Clear, true);
    rig.feed(b"gone");
    enter(&mut rig, Alt::Clear, false);
    enter(&mut rig, Alt::Clear, true);
    assert!(rig
        .rows_text_on(ScreenKey::Alternate)
        .iter()
        .all(|r| r.trim().is_empty()));
}

#[test]
fn each_screen_keeps_its_own_saved_cursor_and_the_cursor_copy_keeps_the_pending_wrap() {
    // Key mutation: the cursor copy drops pending_wrap.
    let mut rig = Rig::new(4, 5);
    rig.feed(b"\x1b[2;2H\x1b7\x1b[1;1Habcde");
    assert!(rig.term().screen_state().cursor.pending_wrap);
    enter(&mut rig, Alt::Plain, true);
    assert!(rig.term().screen_state().cursor.pending_wrap);
    assert_eq!(rig.term().screen_state().cursor.col, 4);
    assert!(rig.term().state(ScreenKey::Alternate).saved.is_none());
    assert!(rig.term().state(ScreenKey::Primary).saved.is_some());
}

#[test]
fn a_switch_copies_the_charset_state_and_ends_the_pen_hyperlink_on_the_screen_left() {
    let mut rig = Rig::new(4, 10);
    rig.feed(b"\x1b(0\x1b]8;;https://a.example/\x1b\\");
    enter(&mut rig, Alt::Plain, true);
    assert_eq!(
        rig.term().state(ScreenKey::Alternate).charsets,
        rig.term().state(ScreenKey::Primary).charsets
    );
    assert_eq!(
        rig.term().state(ScreenKey::Primary).pen.style.style().link,
        LinkId::NONE
    );
}

#[test]
fn the_kitty_stack_of_each_screen_survives_a_1049_round_trip() {
    let mut rig = Rig::new(4, 10);
    rig.feed(b"\x1b[>3u");
    enter(&mut rig, Alt::SaveClear, true);
    rig.feed(b"\x1b[?u");
    assert_eq!(rig.reply_bytes(), b"\x1b[?0u");
    rig.feed(b"\x1b[>1u");
    enter(&mut rig, Alt::SaveClear, false);
    rig.feed(b"\x1b[?u");
    assert_eq!(rig.reply_bytes(), b"\x1b[?3u");
    enter(&mut rig, Alt::SaveClear, true);
    rig.feed(b"\x1b[?u");
    assert_eq!(rig.reply_bytes(), b"\x1b[?1u");
}

#[test]
fn leaving_the_alternate_screen_frees_its_graphics_in_every_mode_but_entering_does_not() {
    let mut rig = Rig::new(4, 10);
    for (mode, expect) in [(Alt::Plain, 1), (Alt::Clear, 2), (Alt::SaveClear, 3)] {
        enter(&mut rig, mode, true);
        assert_eq!(rig.hook().released, expect - 1);
        enter(&mut rig, mode, false);
        assert_eq!(rig.hook().released, expect);
    }
}

#[test]
fn a_flood_of_1049_toggles_keeps_the_terminal_valid() {
    let mut rig = Rig::new(4, 10);
    for i in 0..2000 {
        rig.feed(b"x");
        enter(&mut rig, Alt::SaveClear, i % 2 == 0);
    }
    assert_eq!(rig.invariants(), Ok(()));
}

use crate::effects::Effect;

#[test]
fn the_alternate_screen_modes_work_from_bytes() {
    let mut rig = Rig::new(4, 10);
    rig.feed(b"main\x1b[?1049h");
    assert_eq!(rig.screen_key(), ScreenKey::Alternate);
    rig.feed(b"\x1b[?1049l");
    assert_eq!(rig.screen_key(), ScreenKey::Primary);
    rig.feed(b"\x1b[?47h");
    assert_eq!(rig.screen_key(), ScreenKey::Alternate);
    rig.feed(b"\x1b[?1047l");
    assert_eq!(rig.screen_key(), ScreenKey::Primary);
}

#[test]
fn deccolm_without_mode_40_only_clears_mode_3() {
    // Key mutation: DECCOLM acts without mode 40.
    let mut rig = Rig::new(4, 10);
    rig.feed(b"text\x1b[3;3H\x1b[?3h");
    assert!(rig
        .effects()
        .iter()
        .all(|e| !matches!(e, Effect::Resize { .. })));
    assert!(rig.rows_text()[0].starts_with("text"));
    assert_eq!(rig.term().screen_state().cursor.row, 2);
    rig.feed(b"\x1b[?3$p");
    assert_eq!(rig.reply_bytes(), b"\x1b[?3;2$y");
}

#[test]
fn deccolm_with_mode_40_clears_homes_resets_margins_and_asks_the_host() {
    let mut rig = Rig::new(4, 10);
    rig.feed(b"text\x1b[2;3r\x1b[?40h\x1b[?3h");
    assert!(matches!(
        rig.effects().as_slice(),
        [Effect::Resize { rows: 4, cols: 132 }]
    ));
    assert!(rig.rows_text()[0].trim().is_empty());
    assert_eq!(
        (
            rig.term().screen_state().cursor.row,
            rig.term().screen_state().cursor.col
        ),
        (0, 0)
    );
    assert_eq!((rig.term().region.top, rig.term().region.bottom), (0, 3));
    rig.feed(b"\x1b[?3l");
    assert!(matches!(
        rig.effects().as_slice(),
        [Effect::Resize { rows: 4, cols: 80 }]
    ));
}

#[test]
fn the_size_report_and_the_visibility_report_follow_their_modes_on() {
    let mut rig = Rig::new(4, 10);
    rig.set_cell_px(2, 4);
    rig.feed(b"\x1b[?2048h");
    assert_eq!(rig.reply_bytes(), b"\x1b[48;4;10;16;20t");
    rig.feed(b"\x1b[?2033h");
    assert_eq!(rig.reply_bytes(), b"\x1b[?999;1n");
    rig.feed(b"\x1b[?2031h");
    assert!(rig.reply_bytes().is_empty());
}
