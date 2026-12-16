//! Rebuilding cells from a stored line.

mod history_support;
use history_support::{Rig, D};
use tililix_engine::storage::{
    cells_of_line, Cell, CellAttrs, Color, FrozenLine, LinkId, Style, Wide,
};

/// Scrolls row 0 into history and returns the first stored line.
fn stored(r: &mut Rig) -> FrozenLine {
    r.cur = 1;
    r.lines(8, "f");
    r.s.settle(&r.t);
    let first = r.s.frozen().first_line();
    r.s.frozen().line(first).unwrap().unwrap()
}

fn rig() -> Rig {
    Rig::new(3, 40).small_blocks(2)
}

#[test]
fn ascii_comes_back_cell_for_cell() {
    let mut r = rig();
    r.s.grid_mut().put_ascii(0, 0, b"hello", D, CellAttrs::NONE);
    let line = stored(&mut r);
    let cells = cells_of_line(&line, &mut r.t).expect("builds");
    let text: String = cells.iter().map(|c| c.scalar().unwrap()).collect();
    assert_eq!(text, "hello");
}

#[test]
fn a_wide_character_is_a_wide_cell_and_a_spacer_tail() {
    let mut r = rig();
    r.s.grid_mut().put_ascii(0, 0, b"a", D, CellAttrs::NONE);
    let _ = r.s.grid_mut().put(0, 1, '\u{4e2d}', 2, D, CellAttrs::NONE);
    r.s.grid_mut().put_ascii(0, 3, b"b", D, CellAttrs::NONE);
    let line = stored(&mut r);
    let cells = cells_of_line(&line, &mut r.t).unwrap();
    let wides: Vec<_> = cells.iter().map(Cell::wide).collect();
    assert_eq!(
        wides,
        [Wide::Narrow, Wide::Wide, Wide::SpacerTail, Wide::Narrow]
    );
}

#[test]
fn a_cluster_with_a_combining_mark_is_one_cluster_cell() {
    let mut r = rig();
    let _ =
        r.s.grid_mut()
            .put_cluster(&mut r.t, 0, 0, "e\u{301}", 1, D, CellAttrs::NONE);
    r.s.grid_mut().put_ascii(0, 1, b"x", D, CellAttrs::NONE);
    let line = stored(&mut r);
    let cells = cells_of_line(&line, &mut r.t).unwrap();
    assert_eq!(cells.len(), 2);
    let idx = cells[0].cluster_index().expect("a cluster cell");
    assert_eq!(r.t.cluster(idx), "e\u{301}");
}

/// Catches: styles taken from the wrong run (an off-by-one in the run start comparison).
#[test]
fn styled_runs_give_each_cell_its_style() {
    let mut r = rig();
    let red = r.t.intern_style(Style {
        fg: Color::Palette(1),
        ..Style::default()
    });
    r.s.grid_mut().put_ascii(0, 0, b"ab", D, CellAttrs::NONE);
    r.s.grid_mut().put_ascii(0, 2, b"cd", red, CellAttrs::NONE);
    let line = stored(&mut r);
    let cells = cells_of_line(&line, &mut r.t).unwrap();
    let styles: Vec<_> = cells.iter().map(|c| c.style() == red).collect();
    assert_eq!(styles, [false, false, true, true]);
}

#[test]
fn a_link_run_is_interned_again() {
    let mut r = rig();
    let link = r.t.intern_link(None, "https://example.test/").unwrap();
    let st = r.t.intern_style(Style {
        link,
        ..Style::default()
    });
    r.s.grid_mut().put_ascii(0, 0, b"go", st, CellAttrs::NONE);
    r.s.grid_mut().put_ascii(0, 2, b"x", D, CellAttrs::NONE);
    let line = stored(&mut r);
    let cells = cells_of_line(&line, &mut r.t).unwrap();
    let linked: Vec<_> = cells
        .iter()
        .map(|c| r.t.style(c.style()).link != LinkId::NONE)
        .collect();
    assert_eq!(linked, [true, true, false]);
}

/// Catches: trusting the stored `cells` count for the up-front reserve.
#[test]
fn a_lying_cell_count_does_not_drive_the_allocation() {
    let mut r = rig();
    r.s.grid_mut().put_ascii(0, 0, b"x", D, CellAttrs::NONE);
    let mut line = stored(&mut r);
    line.cells = u32::MAX;
    let cells = cells_of_line(&line, &mut r.t).expect("bounded by the text");
    assert_eq!(cells.len(), 1);
}
