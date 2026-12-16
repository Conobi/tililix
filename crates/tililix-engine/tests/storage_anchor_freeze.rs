//! A pending row's anchors become frozen positions with the same logical `Pos`.

mod history_support;
mod reader_support;
use reader_support::*;
use tililix_engine::storage::{AnchorPolicy, AnchorState, Pos};

/// `Rig::small_blocks` freezes inline once four rows are pending; this keeps rows pending so
/// that `freeze_batch` is the call that converts them.
fn keep_pending(rig: &mut Rig) {
    let mut l = *rig.s.frozen().limits();
    l.batch_rows = 1_000;
    rig.s.frozen_mut().set_limits(l);
}

#[test]
fn freeze_batch_converts_pending_anchors() {
    let mut rig = Rig::new(4, 20).small_blocks(8);
    keep_pending(&mut rig);
    rig.lines(6, "c");
    let p = at(&rig.s, 0, 1);
    let a = rig.s.track(p, AnchorPolicy::DropOnChange).unwrap();
    rig.lines(30, "d");
    assert!(rig.s.pending_len() > 0, "the row is still pending");
    assert_eq!(rig.s.anchor_pos(a), AnchorState::At(p));
    let r = rig.s.freeze_batch(1000, &rig.t);
    assert!(r.rows > 0);
    assert_eq!(rig.s.anchor_pos(a), AnchorState::At(p));
    assert!(
        rig.s.frozen().frozen_end() > p.line,
        "the anchor's line is stored now"
    );
}

/// Catches: the start offset taken from the closed line count instead of `open_cells`, which
/// shifts every anchor on a row that continues the open line by the open prefix.
#[test]
fn an_anchor_on_a_wrapped_continuation_keeps_its_offset_when_the_row_freezes() {
    let mut rig = Rig::new(5, 10).small_blocks(8);
    rig.line(&"w".repeat(35)); // rows 0..3: one logical line
    rig.line("s1"); // the next line feed scrolls the first row of the wrapped line away
    let p = at(&rig.s, 0, 3); // second row of the wrapped line
    assert_eq!(p.off, 13);
    let a = rig.s.track(p, AnchorPolicy::DropOnChange).unwrap();
    rig.lines(6, "n");
    assert_eq!(
        rig.s.anchor_pos(a),
        AnchorState::At(p),
        "wherever the row is now"
    );
    rig.s.freeze_batch(1000, &rig.t);
    rig.s.settle(&rig.t);
    assert_eq!(rig.s.anchor_pos(a), AnchorState::At(p));
    assert!(rig.s.frozen().frozen_end() > p.line);
}

/// Catches: an anchor left on `Pos { line, off }` of the uncut line, which does not exist once
/// the freezer cut the line into pieces (the offset is relative to the piece).
#[test]
fn an_anchor_in_a_piece_cut_off_a_huge_line_lands_in_that_piece() {
    let mut rig = Rig::new(16, 80).small_blocks(8);
    let limits = rig.s.frozen().limits().with_max_line_bytes(520);
    rig.s.frozen_mut().set_limits(limits);
    rig.line(&"p".repeat(1000)); // rows 0..12 of the grid, one logical line
    let line = at(&rig.s, 0, 0).line;
    let early = rig
        .s
        .track(at(&rig.s, 6, 70), AnchorPolicy::DropOnChange)
        .unwrap(); // off 550
    let late = rig
        .s
        .track(at(&rig.s, 11, 5), AnchorPolicy::DropOnChange)
        .unwrap(); // off 885
    assert_eq!(pos_of(&rig.s, early), Pos { line, off: 550 });
    rig.lines(20, "n"); // everything scrolls out and freezes
    rig.s.settle(&rig.t);
    let next = line.saturating_add(1);
    assert_eq!(
        rig.s.anchor_pos(early),
        AnchorState::At(Pos {
            line: next,
            off: 30
        })
    );
    assert_eq!(
        rig.s.anchor_pos(late),
        AnchorState::At(Pos {
            line: next,
            off: 365
        })
    );
    assert_eq!(rig.s.frozen().line_cells(line), Some(520));
}

#[test]
fn a_hard_close_that_trims_blanks_keeps_an_anchor_past_the_text() {
    let mut rig = Rig::new(4, 20).small_blocks(8);
    rig.line("ab");
    let p = Pos {
        line: at(&rig.s, 0, 0).line,
        off: 12,
    }; // blank cells past the text
    let a = rig.s.track(p, AnchorPolicy::DropOnChange).unwrap();
    rig.lines(10, "z");
    rig.s.freeze_batch(1000, &rig.t);
    rig.s.settle(&rig.t);
    assert_eq!(
        rig.s.anchor_pos(a),
        AnchorState::At(p),
        "offsets may exceed the line's cells"
    );
}
