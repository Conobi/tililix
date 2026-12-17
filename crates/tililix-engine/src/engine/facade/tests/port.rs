use super::*;
use crate::engine::facade::port::TermPort;
use crate::engine::state::{Term, TermConfig};
use crate::graphics::store::port::{AnchorState, ScreenPort};
use crate::storage::{AnchorPolicy, Region, ScreenSet, TableBudgets};

fn fresh(rows: u16, cols: u16) -> (Term, ScreenSet) {
    let size = Size { rows, cols };
    (
        Term::new(&TermConfig::new(size)),
        ScreenSet::new(size, TableBudgets::default(), 1).unwrap(),
    )
}

#[test]
fn a_tracked_cell_follows_a_scroll_and_reports_its_row() {
    let (mut term, mut set) = fresh(4, 8);
    let (screen, tables) = set.split_active();
    let mut port = TermPort::over(&mut term, screen, tables, (10, 20));
    port.set_cursor(1, 0);
    let pos = port.pos_of_cell(1, 3);
    let a = port.track(pos, AnchorPolicy::DropOnChange).unwrap();
    assert_eq!(port.anchors_in_rows(0..4), vec![(a, pos)]);
    port.set_cursor(3, 0);
    assert_eq!(port.index().delta, -1, "the cursor is on the bottom margin");
    assert_eq!(port.cursor(), (3, 0));
    assert!(matches!(port.anchor_pos(a), AnchorState::At(_)));
    assert_eq!(port.anchors_in_rows(0..1).len(), 1, "row 1 moved to row 0");
    assert_eq!(port.unreachable, 0);
}

#[test]
fn index_above_the_bottom_margin_only_moves_the_cursor() {
    let (mut term, mut set) = fresh(4, 8);
    let (screen, tables) = set.split_active();
    let mut port = TermPort::over(&mut term, screen, tables, (10, 20));
    let report = port.index();
    assert_eq!((report.delta, report.into_history), (0, 0));
    assert_eq!(port.cursor(), (1, 0));
}

#[test]
fn a_term_less_port_answers_reads_and_counts_cursor_writes() {
    let (_term, mut set) = fresh(4, 8);
    let region = Region::full(set.get(ScreenKey::Primary).size());
    let mut port = TermPort::rows(set.get_mut(ScreenKey::Primary), (10, 20), region);
    assert_eq!(
        (port.cursor(), port.region(), port.cell_px()),
        ((0, 0), region, (10, 20))
    );
    assert_eq!(port.unreachable, 0, "&self reads are free");
    port.set_cursor(2, 2);
    let _ = port.index();
    assert_eq!(port.unreachable, 2);
}

#[test]
fn the_inactive_screen_can_be_ported_while_the_active_one_is_borrowed() {
    let (mut term, mut set) = fresh(4, 8);
    let (screen, inactive, tables) = set.split_pair();
    let mut active = TermPort::over(&mut term, screen, tables, (10, 20));
    let region = Region::full(inactive.size());
    let mut other = TermPort::rows(inactive, (10, 20), region);
    let pos = other.pos_of_cell(0, 0);
    assert!(other.track(pos, AnchorPolicy::DropOnChange).is_ok());
    assert_eq!(
        active.anchors_in_rows(0..4),
        vec![],
        "anchors are per screen"
    );
}
