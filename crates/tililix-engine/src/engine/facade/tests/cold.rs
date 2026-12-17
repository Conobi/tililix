use super::*;
use crate::clipboard::ReadPolicy;
use crate::effects::{Answer, ClipboardContents, ProgressState};
use crate::engine::modes::Mode;

#[test]
fn da1_xtversion_enq_and_decrqm_answer_from_the_host_facts() {
    let mut e = engine(4, 10);
    assert_eq!(drained(&mut e, b"\x1b[c").0, DA1);
    assert_eq!(drained(&mut e, b"\x1b[>q").0, b"\x1bP>|tililix 1\x1b\\");
    assert_eq!(
        drained(&mut e, b"\x05").0,
        b"",
        "the default answerback is empty"
    );
    assert_eq!(drained(&mut e, b"\x1b[?25$p").0, b"\x1b[?25;1$y");
}

#[test]
fn osc_52_clipboard_read_is_answered_in_order_with_replies_around_it() {
    let mut e = engine_with_clipboard(ClipboardPolicy {
        write: true,
        read: ReadPolicy::Ask,
    });
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    e.feed(b"\x1b[c\x1b]52;c;?\x07\x1b[c", &mut fx);
    let (id, _) = take_request(&mut fx).unwrap();
    assert_eq!(
        reply_bytes(&e),
        DA1_52,
        "the second DA1 waits behind the pending slot"
    );
    e.answer(
        id,
        Answer::Clipboard(Some(ClipboardContents::new(b"hi".to_vec()))),
        &mut fx,
    );
    let want = [DA1_52, b"\x1b]52;c;aGk=\x07", DA1_52].concat();
    assert_eq!(reply_bytes(&e), want);
}

#[test]
fn a_window_resize_request_is_clamped_before_the_effect() {
    let mut e = engine(4, 10);
    let (_, fx) = drained(&mut e, b"\x1b[8;65535;65535t");
    assert!(
        matches!(
            fx.as_slice(),
            [Effect::Resize {
                rows: 65535,
                cols: 512
            }]
        ),
        "65535 * 512 <= MAX_GRID_CELLS < 65535 * 513: {fx:?}"
    );
    let (_, fx) = drained(&mut e, b"\x1b[8;0;30t");
    assert!(
        matches!(fx.as_slice(), [Effect::Resize { rows: 4, cols: 30 }]),
        "{fx:?}"
    );
    assert_eq!(
        e.size(),
        Size { rows: 4, cols: 10 },
        "a request never resizes the grid itself"
    );
}

#[test]
fn a_title_with_controls_is_stored_raw_and_never_echoed_into_a_reply() {
    let mut e = engine(4, 10);
    let (r, _) = drained(&mut e, "\x1b]2;a\u{202e}b\u{85}c\x1b\\\x1b[21t".as_bytes());
    assert_eq!(e.title(), "a\u{202e}b\u{85}c");
    assert_eq!(
        r, b"",
        "CSI 21 t is not answered: titles never reach a reply"
    );
}

#[test]
fn keypad_and_modify_other_keys_reach_the_terminal_state() {
    let mut e = engine(4, 10);
    drained(&mut e, b"\x1b=\x1b[>4;2m");
    assert!(e.m.term.modes.get(Mode::KeypadKeys));
    assert!(e.m.term.modify_other_keys_2);
    drained(&mut e, b"\x1b>\x1b[>4;0m");
    assert!(!e.m.term.modes.get(Mode::KeypadKeys) && !e.m.term.modify_other_keys_2);
}

#[test]
fn xtshiftescape_is_ignored() {
    let mut e = engine(4, 10);
    let before = e.m.term.modes.current().bits();
    let (r, fx) = drained(&mut e, b"\x1b[>0s\x1b[>1s");
    assert!(r.is_empty() && fx.is_empty());
    assert_eq!(e.m.term.modes.current().bits(), before);
}

#[test]
fn modes_2048_and_2033_answer_when_set_in_the_hot_path() {
    let mut e = engine(4, 10);
    assert_eq!(drained(&mut e, b"\x1b[?2048h").0, b"\x1b[48;4;10;0;0t");
    assert_eq!(drained(&mut e, b"\x1b[?2033h").0, b"\x1b[?999;1n");
    e.set_visible(false);
    assert_eq!(reply_bytes(&e), b"\x1b[?999;2n");
}

#[test]
fn ris_inside_a_feed_resets_and_the_rest_of_the_feed_prints_on_the_new_state() {
    let mut e = engine(4, 10);
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    e.feed(b"\x1b]2;t\x07abc\x1bcxyz", &mut fx);
    assert_eq!(text(&e), vec!["xyz", "", "", ""]);
    assert_eq!(e.title(), "");
    let screen = e.m.screens.get(ScreenKey::Primary);
    assert_eq!(screen.pending_len(), 0);
    assert_eq!(screen.frozen().first_line(), screen.frozen().frozen_end());
}

#[test]
fn ris_hides_a_progress_bar_only_when_one_is_shown() {
    let progress = |fx: Vec<Effect>| -> Vec<ProgressState> {
        fx.into_iter()
            .filter_map(|f| match f {
                Effect::Progress(p) => Some(p),
                _ => None,
            })
            .collect()
    };
    let mut e = engine(4, 10);
    assert_eq!(progress(drained(&mut e, b"\x1bc").1), []);
    assert_eq!(progress(drained(&mut e, b"\x1b]9;4;1;50\x07").1).len(), 1);
    assert_eq!(
        progress(drained(&mut e, b"\x1bc").1),
        [ProgressState::Remove]
    );
    assert_eq!(progress(drained(&mut e, b"\x1bc").1), []);
    drained(&mut e, b"\x1b]9;4;1;50\x07");
    assert_eq!(
        progress(drained(&mut e, b"\x1b]9;4;0\x07\x1bc").1),
        [ProgressState::Remove]
    );
    assert_eq!(progress(drained(&mut e, b"\x1bc").1), []);
}

#[test]
fn a_cold_op_split_at_every_byte_offset_resumes_exactly() {
    for op in [
        &b"\x1b[?1049h"[..],
        b"\x1b[?47h",
        b"\x1b[?1047h",
        b"\x1b[?3h",
        b"\x1bc",
        b"\x1b#8",
        b"\x1b[?1049;2004h",
    ] {
        let whole = [b"ab".as_slice(), op, b"Z"].concat();
        let mut one = engine(4, 10);
        let mut fx = Effects::new(DrainBudget::DEFAULT);
        one.feed(&whole, &mut fx);
        // Chunking cannot show a byte fed twice (both runs would repeat it): the last byte of the
        // operation must never reach a cell.
        let last = char::from(op[op.len() - 1]);
        for key in [ScreenKey::Primary, ScreenKey::Alternate] {
            assert!(
                !text_on(&one, key).concat().contains(last),
                "{op:?}: its last byte printed on {key:?}"
            );
        }
        for cut in 1..whole.len() {
            let mut two = engine(4, 10);
            two.feed(&whole[..cut], &mut fx);
            two.feed(&whole[cut..], &mut fx);
            for key in [ScreenKey::Primary, ScreenKey::Alternate] {
                assert_eq!(text_on(&two, key), text_on(&one, key), "{op:?} cut {cut}");
            }
            assert_eq!(
                (two.m.term.active, two.m.term.modes.current().bits()),
                (one.m.term.active, one.m.term.modes.current().bits())
            );
            assert_eq!(
                two.m.term.screen_state().cursor,
                one.m.term.screen_state().cursor
            );
        }
    }
}

#[test]
fn after_an_alternate_switch_the_next_write_lands_on_the_alternate_screen() {
    let mut e = engine(4, 10);
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    e.feed(b"p\x1b[?1049ha", &mut fx);
    assert_eq!(text_on(&e, ScreenKey::Primary)[0], "p");
    assert_eq!(
        text_on(&e, ScreenKey::Alternate)[0],
        " a",
        "1049 carries the cursor column over; never \"pa\" on one screen"
    );
}

#[test]
fn decaln_and_deccolm_rebuild_the_context() {
    let mut e = engine(3, 6);
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    e.feed(b"\x1b#8Q", &mut fx);
    assert_eq!(text(&e), vec!["QEEEEE", "EEEEEE", "EEEEEE"]);
    e.feed(b"\x1b[?40h\x1b[?3hZ", &mut fx);
    assert!(
        matches!(
            fx.drain().last(),
            Some(Effect::Resize { rows: 3, cols: 132 })
        ),
        "DECCOLM asks the host for 132 columns (mode 40 allows it)"
    );
    assert_eq!(e.size().cols, 6, "the engine does not resize itself");
    assert_eq!(
        text(&e),
        vec!["Z", "", ""],
        "DECCOLM clears and homes, then the text lands"
    );
}

#[test]
fn a_cold_op_consumes_exactly_its_own_bytes() {
    // The final byte of the sequence must not be printed again after the resume.
    for (op, primary, alt) in [
        (&b"\x1b[?1049h"[..], "ab", "  Z"),
        (b"\x1b[?47h", "ab", "  Z"),
        (b"\x1bc", "Z", ""),
    ] {
        let mut e = engine(4, 10);
        let mut fx = Effects::new(DrainBudget::DEFAULT);
        let input = [b"ab".as_slice(), op, b"Z"].concat();
        let fed = e.feed(&input, &mut fx);
        assert_eq!(fed.consumed, input.len(), "{op:?}");
        assert_eq!(text_on(&e, ScreenKey::Primary)[0], primary, "{op:?}");
        assert_eq!(text_on(&e, ScreenKey::Alternate)[0], alt, "{op:?}");
    }
}
