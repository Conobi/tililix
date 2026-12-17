//! Cells cleared by an erase or a scroll take the pen's background and nothing else.

use tililix_engine::engine::rig::Rig;
use tililix_engine::storage::{Color, Style, Underline};

fn style_at(r: &Rig, row: u16, col: u16) -> Style {
    let cell = r
        .screens()
        .get(tililix_engine::storage::ScreenKey::Primary)
        .grid()
        .cell(row, col);
    r.screens().tables().style(cell.style())
}

fn rig() -> Rig {
    let mut r = Rig::new(4, 8);
    r.feed(b"aaaaaaaa\r\nbbbbbbbb\r\ncccccccc\r\ndddddddd");
    // underline, strike, bold, italic and a blue background
    r.feed(b"\x1b[4;9;1;3;44m");
    r
}

fn only_the_background(s: &Style) -> bool {
    s.bg == Color::Palette(4)
        && s.attrs.underline() == Underline::None
        && !s.attrs.strike()
        && !s.attrs.bold()
        && !s.attrs.italic()
}

#[test]
fn erases_and_edits_fill_with_the_background_only() {
    let sequences: [(&[u8], u16, u16); 9] = [
        (b"\x1b[1;1H\x1b[K", 0, 3),
        (b"\x1b[1;1H\x1b[2K", 0, 3),
        (b"\x1b[1;1H\x1b[3X", 0, 1),
        (b"\x1b[1;1H\x1b[J", 3, 3),
        (b"\x1b[4;1H\x1b[1J", 0, 3),
        (b"\x1b[2;1H\x1b[2L", 1, 3),
        (b"\x1b[1;1H\x1b[2S", 3, 3),
        (b"\x1b[1;1H\x1b[2T", 0, 3),
        (b"\x1b[1;1H\x1b[3@", 0, 1),
    ];
    for (seq, row, col) in sequences {
        let mut r = rig();
        r.feed(seq);
        let s = style_at(&r, row, col);
        assert!(only_the_background(&s), "{seq:?}: {s:?}");
    }
}

#[test]
fn a_printed_space_keeps_the_underline() {
    let mut r = rig();
    r.feed(b"\x1b[1;1H ");
    let s = style_at(&r, 0, 0);
    assert_eq!(s.attrs.underline(), Underline::Single);
    assert!(s.attrs.strike());
}
