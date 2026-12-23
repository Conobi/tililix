//! locate, row maps, view windows and the NotReady/converge contract.

mod history_support;
mod reader_support;
use reader_support::*;
use tililix_engine::storage::{
    BlockCache, LineCell, LocateLimits, Pos, ReadError, RowSpan, DEFAULT_CACHE_BYTES,
};

#[test]
fn locate_agrees_with_row_of_and_pos_at_row() {
    let mut rig = Rig::new(4, 30).small_blocks(8);
    for i in 0..80 {
        rig.line(&format!("{i:03} {}", "z".repeat((i * 7) % 90)));
    }
    rig.s.settle(&rig.t);
    let snap = rig.s.history();
    converge(&snap, 20, 64 * 1024);
    let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
    for raw in (snap.first_line().get()..snap.sealed_end().get()).step_by(7) {
        let line = id_at(raw);
        let len = snap.line(line).unwrap().unwrap().text.len();
        let mut out = Vec::new();
        snap.locate(
            20,
            line,
            &[0, len / 2, len],
            &LocateLimits {
                max_scan_bytes: 1 << 20,
            },
            &mut cache,
            &mut out,
        )
        .unwrap();
        for (off, cell) in [0, len / 2, len].iter().zip(&out) {
            let LineCell::At { row, col, .. } = *cell else {
                panic!("{cell:?}")
            };
            let back = snap.pos_at_row(20, row, col, &mut cache).unwrap().unwrap();
            assert_eq!(back.line, line, "off {off}");
        }
    }
}

/// Catches: position queries guessing a row count from unfinished block scans instead of
/// answering NotReady.
#[test]
fn row_position_is_not_ready_then_converges_after_maintain() {
    let mut rig = Rig::new(4, 30).small_blocks(4);
    // Wide text: a line with no wide cell is counted from its cells and never waits for a scan.
    for i in 0..300 {
        rig.line(&format!("{i:03} {}", "\u{4e2d}".repeat(700)));
    }
    rig.s.settle(&rig.t);
    let snap = rig.s.history();
    let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
    let pos = Pos {
        line: id_at(snap.sealed_end().get() - 1),
        off: 0,
    };
    assert!(matches!(
        snap.row_of(37, pos, &mut cache),
        Err(ReadError::NotReady)
    ));
    converge(&snap, 37, 64 * 1024);
    let r = snap.row_of(37, pos, &mut cache).unwrap();
    assert!(r.row > 1000);
}

#[test]
fn line_of_row_and_rows_of_lines_are_inverse_across_a_width_change() {
    let mut rig = Rig::new(4, 30).small_blocks(8);
    for i in 0..60 {
        rig.line(&format!("{i:03} {}", "k".repeat((i * 11) % 150)));
    }
    rig.s.settle(&rig.t);
    let snap = rig.s.history();
    let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
    for width in [80u16, 33, 7] {
        converge(&snap, width, 64 * 1024);
        let total = snap.total_rows(width, &mut cache).unwrap();
        assert!(total.exact);
        for row in (0..total.rows).step_by(13) {
            let (line, k) = snap.line_of_row(width, row, &mut cache).unwrap().unwrap();
            let span = snap
                .rows_of_lines(width, line..line.saturating_add(1), &mut cache)
                .unwrap();
            assert_eq!(span.first_row + u64::from(k), row, "width {width}");
            assert!(k < span.rows);
        }
        assert_eq!(
            snap.line_of_row(width, total.rows, &mut cache).unwrap(),
            None
        );
    }
}

#[test]
fn a_pruned_line_gives_the_pruned_cell_and_the_pruned_span() {
    let mut rig = Rig::new(4, 30).small_blocks(8);
    rig.s.set_history_budget(budget_lines(10));
    rig.lines(40, "u");
    rig.s.settle(&rig.t);
    let snap = rig.s.history();
    converge(&snap, 20, 64 * 1024);
    let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
    let pruned = id_at(snap.first_line().get() - 1);
    let mut out = Vec::new();
    snap.locate(
        20,
        pruned,
        &[0],
        &LocateLimits {
            max_scan_bytes: 1 << 20,
        },
        &mut cache,
        &mut out,
    )
    .unwrap();
    assert_eq!(out, vec![LineCell::Pruned]);
    let span = snap
        .rows_of_lines(20, pruned..pruned.saturating_add(1), &mut cache)
        .unwrap();
    assert_eq!(span, RowSpan::PRUNED);
}

/// Catches: a window that reports every line as fully shown (the viewport would then draw a
/// continuation row as the start of a line).
#[test]
fn view_lines_names_the_first_and_last_line_of_a_window_with_offsets() {
    let mut rig = Rig::new(4, 30).small_blocks(8);
    for i in 0..40 {
        rig.line(&format!("{i:03} {}", "v".repeat(96))); // 100 cells: four rows at 30 columns
    }
    rig.s.settle(&rig.t);
    let snap = rig.s.history();
    converge(&snap, 30, 64 * 1024);
    let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
    let mut out = Vec::new();
    snap.view_lines(30, 6, 5, &mut cache, &mut out).unwrap(); // rows 6..11: line 1 rows 2-3, line 2 rows 0-2
    assert_eq!(out.len(), 2);
    assert_eq!(
        (
            out[0].line,
            out[0].first_off,
            out[0].line_start,
            out[0].line_end
        ),
        (id_at(snap.first_line().get() + 1), 60, false, true)
    );
    assert_eq!(
        (
            out[1].line,
            out[1].first_off,
            out[1].line_start,
            out[1].line_end
        ),
        (id_at(snap.first_line().get() + 2), 0, true, false)
    );
}

/// `CONTINUES` marks a piece the size limit cut: the next stored line continues it.
#[test]
fn continues_reports_a_cut_piece_and_not_the_last_piece_or_a_plain_line() {
    let mut rig = Rig::new(4, 80).small_blocks(2);
    let limits = rig.s.frozen().limits().with_max_line_bytes(520);
    rig.s.frozen_mut().set_limits(limits);
    rig.line(&"p".repeat(1200)); // pieces of 520, 520 and 160 cells
    rig.line("plain");
    rig.lines(10, "t");
    rig.s.settle(&rig.t);
    let snap = rig.s.history();
    let first = snap.first_line().get();
    let c: Vec<bool> = (0..4)
        .map(|i| snap.continues(id_at(first + i)).unwrap())
        .collect();
    assert_eq!(c, vec![true, true, false, false]);
}
