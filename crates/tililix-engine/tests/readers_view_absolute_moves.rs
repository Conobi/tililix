//! Absolute view moves (`ToRow`, `ToPos`, `ToLineRow`) and the work limit: they answer at once
//! from estimates, say how far to trust the distance, and are exact when counts are in.
#![allow(clippy::arithmetic_side_effects, clippy::indexing_slicing)]

mod history_support;
mod move_support;
use history_support::brute_rows::Model;
use move_support::*;
use tililix_engine::engine::ViewScroll;
use tililix_engine::storage::{
    BlockCache, FreezeLimits, HistoryBudget, LineId, Pos, ScreenKey, SealedRows, Size, ViewTop,
    WidthStep, DEFAULT_CACHE_BYTES,
};

fn wide_lines(n: usize) -> Vec<String> {
    (0..n)
        .map(|i| format!("{i} \u{4e2d}\u{6587} {}", "w".repeat(60)))
        .collect()
}

fn id(raw: u64) -> LineId {
    history_support::id_at(raw)
}

/// Catches: a drag that lands on a wrong block while counts are estimated, a landing that is not
/// the oracle's once they are exact, and an exactness flag that lies.
#[test]
fn to_row_matches_the_oracle_when_exact_and_lands_in_the_right_block_otherwise() {
    let mut r = R::new(4, 20, 4);
    r.feed_lines(&wide_lines(400));
    r.seal();
    let snap = r.snapshot();
    let m = Model::from_snapshot(&snap);
    let total = m.total(20);
    let block_rows = (0..m.lines.len())
        .step_by(4)
        .map(|i| {
            m.lines[i..(i + 4).min(m.lines.len())]
                .iter()
                .map(|l| l.rows(20))
                .sum::<u64>()
        })
        .max()
        .unwrap_or(0);
    let mut last = None;
    let estimate = snap
        .sealed_rows(20, &mut BlockCache::new(DEFAULT_CACHE_BYTES))
        .expect("rows");
    for r_asked in (0..estimate.rows).step_by(37) {
        let got = r.e.scroll_view_by(ViewScroll::ToRow(r_asked));
        let pos = r.pos().expect("anchored in history");
        assert!(last.is_none_or(|p| p <= pos), "monotone in the row");
        last = Some(pos);
        // Estimates count one row per line: the landing is the line the estimate falls on, so
        // its true row is at or after the row asked, within the lines it skipped.
        let truth = m.row_of_pos(20, pos);
        assert!(
            truth >= r_asked,
            "row {r_asked} landed above itself on {truth}"
        );
        assert!(
            pos.line.get() - m.first <= r_asked + block_rows,
            "row {r_asked} landed on line {}",
            pos.line.get() - m.first
        );
        let _ = got;
    }
    r.count_everything(20);
    for r_asked in (0..total).step_by(11) {
        let got = r.e.scroll_view_by(ViewScroll::ToRow(r_asked));
        assert_eq!(r.pos(), m.pos_at_row(20, r_asked), "row {r_asked}");
        assert!(got.rows_moved_exact, "counts are in: {got:?}");
        assert_eq!(r.viewport().offset, r_asked);
    }
}

/// Catches: `ToRow` past the last legal top not following, and `Top`/`Bottom` distances that lie.
#[test]
fn a_drag_past_the_last_top_follows_and_top_and_bottom_report_their_distance() {
    let mut r = R::new(4, 20, 4);
    r.feed_lines(&wide_lines(100));
    r.seal();
    let v = r.viewport();
    let got = r.e.scroll_view_by(ViewScroll::ToRow(u64::MAX));
    assert_eq!((got.top, got.rows_moved), (ViewTop::Follow, 0));
    let top = r.e.scroll_view_by(ViewScroll::Top);
    assert!(top.rows_moved < 0 && matches!(top.top, ViewTop::At(_)));
    assert!(!top.rows_moved_exact, "counts are estimates: {top:?}");
    assert!(top.rows_moved.unsigned_abs() <= v.total - v.len + 1);
    let down = r.e.scroll_view_by(ViewScroll::Bottom);
    assert_eq!(down.top, ViewTop::Follow);
    r.count_everything(20);
    let v = r.viewport();
    let exact_top = r.e.scroll_view_by(ViewScroll::Top);
    assert!(exact_top.rows_moved_exact);
    assert_eq!(
        exact_top.rows_moved,
        -i64::try_from(v.total - v.len).unwrap()
    );
}

/// Catches: a `ToPos` that ignores its context, clamps wrongly at row 0, or keeps a pruned pos.
#[test]
fn to_pos_puts_the_position_the_asked_rows_below_the_top() {
    let mut r = R::new(8, 20, 4);
    r.feed_lines(&wide_lines(200));
    r.seal();
    let snap = r.snapshot();
    let m = Model::from_snapshot(&snap);
    let first = snap.first_line().get();
    let pos = Pos {
        line: id(first + 100),
        off: 0,
    };
    for ctx in [0_u16, 2, 5, 7, 40] {
        let got = r.e.scroll_view_by(ViewScroll::ToPos {
            pos,
            context_rows: ctx,
        });
        let up = i64::from(ctx.min(7));
        let (want, _) = m.walk(20, pos, -up);
        assert_eq!(r.pos(), Some(want), "context {ctx}");
        assert!(matches!(got.top, ViewTop::At(_)));
    }
    r.e.scroll_view_by(ViewScroll::ToPos {
        pos: Pos {
            line: id(first + 1),
            off: 0,
        },
        context_rows: 7,
    });
    assert_eq!(
        r.pos(),
        Some(Pos {
            line: snap.first_line(),
            off: 0
        }),
        "clamped at the first row"
    );
    r.e.screens_mut()
        .get_mut(ScreenKey::Primary)
        .set_history_budget(HistoryBudget::new(Some(50), 1 << 30, 1 << 20).expect("budget"));
    r.seal();
    r.e.scroll_view_by(ViewScroll::ToPos {
        pos,
        context_rows: 3,
    });
    let kept =
        r.e.screens()
            .get(ScreenKey::Primary)
            .history_state()
            .first_line;
    assert_eq!(
        r.pos(),
        Some(Pos { line: kept, off: 0 }),
        "a pruned position shows the oldest row"
    );
}

/// Catches: a search placement that stops at the first piece of a line stored in pieces.
#[test]
fn to_line_row_counts_rows_across_the_pieces_of_a_long_line() {
    let mut r = R::new(4, 20, 4);
    let f = r.e.screens_mut().get_mut(ScreenKey::Primary).frozen_mut();
    let limits = FreezeLimits {
        max_line_bytes: 200,
        ..*f.limits()
    };
    f.set_limits(limits);
    r.feed_lines(&["before".to_owned(), "m".repeat(1000), "after".to_owned()]);
    r.feed_lines(&wide_lines(20));
    r.seal();
    let first = r.snapshot().first_line().get();
    let got = r.e.scroll_view_by(ViewScroll::ToLineRow {
        line: id(first + 1),
        row_in_line: 30,
        context_rows: 0,
    });
    assert!(matches!(got.top, ViewTop::At(_)));
    assert_eq!(
        r.pos(),
        Some(Pos {
            line: id(first + 1 + 1),
            off: 80
        }),
        "pieces are cut at 512 bytes (26 rows): row 30 is row 4 of the second"
    );
}

/// Catches: a walk that holds the lock past its limit, and a reported distance that is not the
/// distance walked.
#[test]
fn a_work_limit_stop_reports_the_rows_really_moved() {
    let mut r = R::new(4, 20, 64);
    r.e.screens_mut()
        .get_mut(ScreenKey::Primary)
        .set_history_budget(HistoryBudget::new(None, 1 << 30, 1 << 20).expect("budget"));
    r.feed_lines(&wide_lines(25_000));
    r.seal();
    let kept = r.e.screens().get(ScreenKey::Primary).history_state();
    assert!(kept.lines > 20_000, "premise: {} lines kept", kept.lines);
    let first = r.e.scroll_view_by(ViewScroll::Lines(i32::MIN));
    assert!(first.stopped_early, "{first:?}");
    assert!(first.rows_moved_exact);
    assert!(
        (-80_010..=-79_990).contains(&first.rows_moved),
        "20 000 lines of 4 rows each: {first:?}"
    );
    let here = r.pos().expect("anchored");
    let again = r.e.scroll_view_by(ViewScroll::Lines(-10));
    assert_eq!((again.rows_moved, again.stopped_early), (-10, false));
    let next = r.e.scroll_view_by(ViewScroll::Lines(i32::MIN));
    assert!(!next.stopped_early && next.rows_moved < -19_000, "{next:?}");
    assert!(r.pos().expect("anchored").line < here.line);
    assert_eq!(r.pos().map(|p| p.line), Some(kept.first_line), "the top");
}

#[test]
fn a_scroll_on_the_alternate_screen_moves_nothing_absolutely_either() {
    let mut r = R::new(4, 20, 4);
    r.feed_lines(&wide_lines(50));
    r.e.feed(b"\x1b[?1049h", &mut r.fx);
    let got = r.e.scroll_view_by(ViewScroll::ToRow(3));
    assert_eq!((got.top, got.rows_moved), (ViewTop::Follow, 0));
}

/// Catches: a resize that leaves the move reading the old width.
#[test]
fn a_move_after_a_resize_walks_at_the_new_width() {
    let mut r = R::new(4, 20, 4);
    r.feed_lines(&wide_lines(100));
    r.seal();
    r.e.resize(Size { rows: 4, cols: 40 }, &mut r.fx)
        .expect("resize");
    r.seal();
    let snap = r.snapshot();
    let m = Model::from_snapshot(&snap);
    r.e.scroll_view(ViewScroll::Top);
    let start = Pos {
        line: snap.first_line(),
        off: 0,
    };
    let got = r.e.scroll_view_by(ViewScroll::Lines(9));
    let (want, moved) = m.walk(40, start, 9);
    assert_eq!((got.rows_moved, r.pos()), (moved, Some(want)));
}

#[test]
fn the_row_index_answers_for_the_estimates_a_drag_uses() {
    let mut r = R::new(4, 20, 4);
    r.feed_lines(&wide_lines(100));
    r.seal();
    let snap = r.snapshot();
    let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
    let rows = snap.sealed_rows(20, &mut cache).expect("rows");
    assert!(!rows.exact && rows.rows > 0);
}

/// Catches: a placement that decodes a whole chain of long pieces under the lock (a program can
/// make one line of thousands of megabyte pieces); it stops at the walker's work limit.
#[test]
fn a_hostile_chain_of_long_pieces_stops_at_the_work_limit() {
    let mut r = R::new(4, 80, 4);
    let f = r.e.screens_mut().get_mut(ScreenKey::Primary).frozen_mut();
    let limits = FreezeLimits {
        max_line_bytes: 64 << 10,
        ..*f.limits()
    };
    f.set_limits(limits);
    r.e.screens_mut()
        .get_mut(ScreenKey::Primary)
        .set_history_budget(HistoryBudget::new(None, 1 << 30, 1 << 20).expect("budget"));
    let chain = "\u{4e2d}".repeat(2_500_000);
    r.feed_lines(&[chain]);
    r.feed_lines(&wide_lines(40));
    r.seal();
    let first = r.snapshot().first_line().get();
    let began = std::time::Instant::now();
    let got = r.e.scroll_view_by(ViewScroll::ToLineRow {
        line: id(first),
        row_in_line: u32::MAX,
        context_rows: 0,
    });
    assert!(got.stopped_early, "{got:?}");
    assert!(began.elapsed() < std::time::Duration::from_millis(400));
}

/// Catches: a byte limit that charges cells, not the text it decodes: lines of a few wide cells
/// that carry a megabyte of combining marks each cost a megabyte to count, and must stop the
/// walk after a couple of lines, not after twenty thousand.
#[test]
fn lines_heavy_in_combining_marks_stop_the_walk_at_the_byte_budget() {
    let mut r = R::new(4, 20, 4);
    r.e.screens_mut()
        .get_mut(ScreenKey::Primary)
        .set_history_budget(HistoryBudget::new(None, 1 << 30, 1 << 20).expect("budget"));
    // A cluster holds at most 65 scalars: 64 marks on a wide letter are 131 bytes in 2 cells.
    let cluster = format!("\u{4e2d}{}", "\u{301}".repeat(64));
    let heavy = cluster.repeat(4_000);
    r.feed_lines(&vec![heavy; 12]);
    r.feed_lines(&wide_lines(40));
    r.seal();
    let kept = r.e.screens().get(ScreenKey::Primary).history_state();
    assert!(kept.lines >= 50, "premise: {kept:?}");
    let began = std::time::Instant::now();
    let got = r.e.scroll_view_by(ViewScroll::Lines(i32::MIN));
    assert!(got.stopped_early, "{got:?}");
    let rows_walked = got.rows_moved.unsigned_abs();
    assert!(
        rows_walked < 8_000 * 6 / 20 + 40,
        "walked {rows_walked} rows: {got:?}"
    );
    eprintln!("walk took {:?}", began.elapsed());
}

/// Catches: a drag whose target block is not counted before it lands: with the blocks before it
/// exact, the landing is the exact row asked, not the start of the block.
#[test]
fn a_drag_into_an_uncounted_block_after_counted_ones_lands_exactly() {
    let mut r = R::new(4, 20, 4);
    r.feed_lines(&wide_lines(200));
    r.seal();
    let snap = r.snapshot();
    let m = Model::from_snapshot(&snap);
    for _ in 0..10_000 {
        let p = snap.advance_widths(20, WidthStep { max_scan_bytes: 1 });
        if p.blocks_done >= 3 {
            break;
        }
    }
    // Rows are asked in estimate coordinates: three counted blocks, then one row per line. Row
    // `counted + 2` is two lines into the fourth block for the estimate, and once that block is
    // counted it is two rows into its first line.
    let counted = m.row_of_pos(
        20,
        Pos {
            line: id(m.first + 12),
            off: 0,
        },
    );
    let got = r.e.scroll_view_by(ViewScroll::ToRow(counted + 2));
    let target = m.pos_at_row(20, counted + 2);
    assert_eq!(r.pos(), target, "{got:?}");
}
