//! The view text invariant: for a fixed anchor, grid size and width, the rows a frame shows
//! depend on the anchor and the stored text only, never on row counts or their estimates.
#![allow(clippy::arithmetic_side_effects, clippy::indexing_slicing)]

mod move_support;
use move_support::*;
use tililix_engine::engine::ViewScroll;
use tililix_engine::storage::ViewTop;

fn history(r: &mut R, n: usize) {
    let lines: Vec<String> = (0..n)
        .map(|i| format!("{i} \u{4e2d}\u{6587} {}", "w".repeat(20 + i % 90)))
        .collect();
    r.feed_lines(&lines);
    r.seal();
}

/// Catches: any read of a count by the frame fill: the rows must be identical after every step
/// of the width scan, while the numbers may differ and never shrink.
#[test]
fn the_view_text_does_not_change_while_counts_finish() {
    for start in [
        ViewScroll::ToRow(150),
        ViewScroll::Lines(-120),
        ViewScroll::Top,
    ] {
        let mut r = R::new(6, 20, 4);
        history(&mut r, 300);
        r.e.scroll_view(ViewScroll::Lines(-200));
        r.e.scroll_view(start);
        assert!(matches!(r.e.view_top(), ViewTop::At(_)), "{start:?}");
        let pos = r.pos();
        let first = r.viewport();
        let text = r.text();
        assert!(!first.exact, "counts are estimates at the start");
        assert!(text.iter().any(|t| !t.is_empty()));
        let mut total = first.total;
        for step in 0..100_000 {
            let done = r.count_step(20, 700);
            let v = r.viewport();
            assert_eq!(r.text(), text, "step {step}: the text moved ({start:?})");
            assert_eq!(r.pos(), pos, "step {step}: the anchor moved");
            assert!(
                v.total >= total,
                "step {step}: total fell {total} -> {}",
                v.total
            );
            assert!(v.offset + v.len <= v.total, "step {step}: {v:?}");
            assert_eq!(v.top, pos, "the viewport names the anchor");
            assert!(
                v.shows_same_text(&first),
                "step {step}: counts alone are no new text"
            );
            total = v.total;
            if done {
                break;
            }
        }
        assert!(r.viewport().exact, "counts finished");
        assert_eq!(r.text(), text);
    }
}

/// Catches: a seal or a prune of older blocks changing the shown rows.
#[test]
fn the_view_text_does_not_change_when_older_blocks_are_pruned() {
    let mut r = R::new(6, 20, 4);
    history(&mut r, 300);
    r.e.scroll_view(ViewScroll::Lines(-30));
    r.viewport();
    let text = r.text();
    r.e.screens_mut()
        .get_mut(tililix_engine::storage::ScreenKey::Primary)
        .set_history_budget(
            tililix_engine::storage::HistoryBudget::new(Some(200), 1 << 30, 1 << 20)
                .expect("budget"),
        );
    r.seal();
    r.viewport();
    assert_eq!(r.text(), text);
}
