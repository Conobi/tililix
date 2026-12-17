//! A narrower grid keeps the cursor's whole wrapped line, not only the row the cursor is on.

use tililix_engine::engine::rig::Rig;

const FIRST: &str = "abcdefghijklmnopqrstuvwxyz0123456789";
const SECOND: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZ";

fn fed(cursor: &[u8]) -> Rig {
    let mut r = Rig::new(6, 12);
    r.set_history(true);
    r.feed(format!("{FIRST}\r\n{SECOND}\r\n").as_bytes());
    r.feed(cursor);
    r
}

fn everything(r: &mut Rig) -> String {
    let mut lines = r.history_lines();
    lines.extend(r.rows_text());
    lines.join("")
}

#[test]
fn a_narrower_grid_keeps_every_row_of_the_cursor_line() {
    let mut r = fed(b"\x1b[3;5H");
    r.resize(6, 7).expect("resizes");
    assert!(everything(&mut r).contains(SECOND));
    assert_eq!(r.rows_text().concat().matches("VWXYZ").count(), 1);
}

#[test]
fn a_cursor_line_taller_than_the_grid_goes_to_history_not_away() {
    let mut r = fed(b"\x1b[1;2H");
    r.resize(3, 4).expect("resizes");
    // The open line is not listed as history yet: widen again and it comes back whole.
    r.resize(6, 30).expect("resizes");
    let seen = everything(&mut r);
    assert!(seen.contains("mnopqrstuvwxyz0123456789"), "{seen:?}");
    let (row, _, _) = r.cursor();
    assert_eq!(row, 0);
}

#[test]
fn rows_below_the_cursor_line_are_the_ones_cut() {
    let mut r = fed(b"\x1b[1;2H");
    r.resize(6, 7).expect("resizes");
    let seen = everything(&mut r);
    assert!(seen.contains("mnopqrstuvwxyz0123456789"), "{seen:?}");
    assert!(!seen.contains("ABCDEFG"), "{seen:?}");
}
