//! `Engine::scroll_view_by` reports the rows the view really moved.

use std::num::NonZeroU64;

use tililix_engine::effects::{DrainBudget, Effects};
use tililix_engine::engine::{Engine, EngineConfig, ViewScroll};
use tililix_engine::storage::Size;

fn engine_with_lines(rows: u16, cols: u16, n: usize) -> (Engine, Effects) {
    let mut e = Engine::with_config(EngineConfig::new(Size { rows, cols }, NonZeroU64::MIN))
        .expect("engine");
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    for i in 0..n {
        e.feed(format!("line {i:03}\r\n").as_bytes(), &mut fx);
    }
    (e, fx)
}

#[test]
fn scroll_by_reports_the_rows_it_moved_not_the_rows_asked() {
    let (mut e, _fx) = engine_with_lines(24, 80, 100);
    let above = -e.scroll_view_by(ViewScroll::Top).rows_moved;
    assert!(
        above >= 70,
        "100 lines leave at least 70 rows above a 24-row grid, got {above}"
    );
    assert_eq!(
        e.scroll_view_by(ViewScroll::Top).rows_moved,
        0,
        "already at the top"
    );
    assert_eq!(e.scroll_view_by(ViewScroll::Bottom).rows_moved, above);
    assert_eq!(e.scroll_view_by(ViewScroll::Lines(-10)).rows_moved, -10);
    assert_eq!(
        e.scroll_view_by(ViewScroll::Lines(-10_000)).rows_moved,
        -(above - 10),
        "clamped at the top"
    );
}

#[test]
fn a_scroll_on_the_alternate_screen_moves_nothing() {
    let (mut e, mut fx) = engine_with_lines(24, 80, 100);
    e.feed(b"\x1b[?1049h", &mut fx);
    assert_eq!(e.scroll_view_by(ViewScroll::Lines(-5)).rows_moved, 0);
}

#[test]
fn scroll_view_and_scroll_view_by_agree_on_the_top() {
    let (mut a, _fa) = engine_with_lines(24, 80, 100);
    let (mut b, _fb) = engine_with_lines(24, 80, 100);
    let by = a.scroll_view_by(ViewScroll::Lines(-7));
    let plain = b.scroll_view(ViewScroll::Lines(-7));
    assert_eq!(by.top, plain);
}
