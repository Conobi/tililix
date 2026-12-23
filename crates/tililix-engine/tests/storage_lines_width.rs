//! Row counts of sealed history at a width: exact, resumable, and equal to a direct wrap.

mod history_support;
mod reader_support;
use proptest::prelude::*;
use reader_support::*;
use tililix_engine::storage::{BlockCache, ReadError, WidthStep, DEFAULT_CACHE_BYTES};

fn mixed(rig: &mut Rig, n: usize) {
    for i in 0..n {
        let len = [3, 17, 40, 95, 250, 1000][i % 6];
        let wide = if i % 7 == 0 { "\u{4e2d}\u{6587}" } else { "" };
        rig.line(&format!("{i:03}{wide}{}", "m".repeat(len)));
    }
}

/// Catches: a scan that counts rows by `cells.div_ceil(width)` (wrong with wide cells at the
/// edge) or that loses the partial state when it resumes.
#[test]
fn the_row_total_of_sealed_history_equals_a_direct_wrap_of_every_line() {
    for width in [1u16, 2, 5, 7, 13, 40, 80, 200] {
        let mut rig = Rig::new(4, 30).small_blocks(8);
        mixed(&mut rig, 90);
        rig.s.settle(&rig.t);
        let snap = rig.s.history();
        let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
        converge(&snap, width, 4096);
        let got = snap.total_rows(width, &mut cache).unwrap();
        assert!(got.exact);
        assert_eq!(got.rows, reference_total(&snap, width), "width {width}");
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]
    /// Catches: the resume cursor landing mid-cluster: any step size gives the same total.
    #[test]
    fn any_scan_step_gives_the_same_total(step in 1usize..3000, width in 1u16..90) {
        let mut rig = Rig::new(4, 30).small_blocks(6);
        mixed(&mut rig, 40);
        rig.s.settle(&rig.t);
        let snap = rig.s.history();
        let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
        converge(&snap, width, step);
        let rows = snap.total_rows(width, &mut cache).unwrap();
        prop_assert!(rows.exact);
        prop_assert_eq!(rows.rows, reference_total(&snap, width));
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]
    /// Catches: counting by cells a line whose clusters are not all one cell wide, or join.
    #[test]
    fn rows_of_any_text_equal_a_direct_wrap(
        lines in prop::collection::vec(
            prop::collection::vec(
                prop::sample::select(vec!["a", " ", "~", "\u{a0}", "\u{ad}", "\u{e9}", "\u{ff}", "\u{100}",
                    "e\u{301}", "\u{436}", "\u{4e2d}", "\u{1f642}", "\u{1f469}\u{200d}\u{1f467}"]),
                0..120,
            ),
            1..12,
        ),
        latin in 0usize..200,
        width in 1u16..50,
    ) {
        let mut rig = Rig::new(4, 30).small_blocks(4);
        rig.line(&"a\u{e9}".repeat(latin));
        for l in &lines {
            rig.line(&l.concat());
        }
        rig.lines(4, "t");
        rig.s.settle(&rig.t);
        let snap = rig.s.history();
        converge(&snap, width, 4096);
        let rows = snap.total_rows(width, &mut BlockCache::new(DEFAULT_CACHE_BYTES)).unwrap();
        prop_assert!(rows.exact);
        prop_assert_eq!(rows.rows, reference_total(&snap, width));
    }
}

/// Catches: walking the text of a line whose cell count tells its rows.
#[test]
fn a_long_latin_line_is_counted_without_reading_it() {
    let mut rig = Rig::new(4, 80).small_blocks(2);
    rig.line(&"w".repeat(1_000_000));
    rig.lines(4, "t");
    rig.s.settle(&rig.t);
    let snap = rig.s.history();
    for width in [1, 7, 80, 200] {
        let p = snap.advance_widths(
            width,
            WidthStep {
                max_scan_bytes: 1024,
            },
        );
        assert_eq!(p.blocks_done, p.blocks_total, "width {width}");
        assert!(p.scanned_bytes < 100, "width {width}: {}", p.scanned_bytes);
        assert_eq!(
            snap.total_rows(width, &mut BlockCache::new(DEFAULT_CACHE_BYTES))
                .unwrap()
                .rows,
            reference_total(&snap, width)
        );
    }
}

#[test]
fn width_progress_inside_a_one_mib_line_resumes() {
    let mut rig = Rig::new(4, 80).small_blocks(2);
    // Wide text: a line with no wide cell is counted from its cells, without a scan.
    rig.line(&"\u{4e2d}".repeat(300_000));
    rig.lines(4, "t");
    rig.s.settle(&rig.t);
    let snap = rig.s.history();
    let mut seen = Vec::new();
    for _ in 0..200 {
        let p = snap.advance_widths(
            80,
            WidthStep {
                max_scan_bytes: 16 * 1024,
            },
        );
        seen.push(p.scanned_bytes);
        if p.blocks_done == p.blocks_total {
            break;
        }
    }
    assert!(seen.len() > 10, "one call never scans the whole line");
    assert!(
        seen.iter().all(|b| *b <= 16 * 1024 + 8),
        "every call stays within its step"
    );
    assert_eq!(
        snap.total_rows(80, &mut BlockCache::new(DEFAULT_CACHE_BYTES))
            .unwrap()
            .rows,
        reference_total(&snap, 80)
    );
}

/// Catches: a corrupt block stopping the scan (the total never becomes exact) or counting a
/// readable neighbour wrongly.
#[test]
fn a_corrupt_block_counts_one_row_per_line_and_does_not_stop_the_scan() {
    let mut rig = Rig::new(4, 30).small_blocks(8);
    mixed(&mut rig, 60);
    rig.s.settle(&rig.t);
    let first = rig.s.frozen().first_line().get();
    corrupt_and_republish(&mut rig, 2); // block 2 holds lines first+16 .. first+24
    let snap = rig.s.history();
    let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
    converge(&snap, 7, 4096);
    let total = snap.total_rows(7, &mut cache).unwrap();
    assert!(total.exact);
    let want: u64 = (first..snap.sealed_end().get())
        .map(|raw| match snap.line(id_at(raw)) {
            Ok(l) => u64::from(direct_rows(&l.unwrap(), 7)),
            Err(ReadError::Corrupt { .. }) => 1,
            Err(e) => panic!("{e:?}"),
        })
        .sum();
    assert_eq!(total.rows, want);
    assert!(matches!(
        snap.line(id_at(first + 16)),
        Err(ReadError::Corrupt { .. })
    ));
    assert!(
        snap.line(id_at(first + 15)).unwrap().is_some(),
        "the neighbour still reads"
    );
}

/// Catches: a block of lines with no wide cell waiting for the width scan: its rows come from the
/// resident cell counts, so the total is exact at once, at any width, with nothing scanned.
#[test]
fn a_history_of_narrow_non_ascii_lines_is_exact_before_any_scan() {
    let mut rig = Rig::new(4, 30).small_blocks(4);
    for i in 0..200 {
        rig.line(&format!("{i:03} {}", "\u{23ce}".repeat(400)));
    }
    rig.s.settle(&rig.t);
    let snap = rig.s.history();
    for width in [1u16, 7, 30, 80, 250, 400, 401, 1000] {
        let got = snap
            .total_rows(width, &mut BlockCache::new(DEFAULT_CACHE_BYTES))
            .unwrap();
        assert!(got.exact, "width {width}");
        assert_eq!(got.rows, reference_total(&snap, width), "width {width}");
        let p = snap.advance_widths(
            width,
            WidthStep {
                max_scan_bytes: 16 * 1024,
            },
        );
        assert_eq!(p.scanned_bytes, 0, "width {width}");
        assert_eq!(p.blocks_done, p.blocks_total, "width {width}");
    }
}

/// Catches: a wide cell sliding under the cell-count rule: such a block still waits for its scan.
#[test]
fn a_history_with_wide_cells_still_waits_for_the_scan() {
    let mut rig = Rig::new(4, 30).small_blocks(4);
    for i in 0..200 {
        rig.line(&format!("{i:03} \u{4e2d}{}", "\u{23ce}".repeat(400)));
    }
    rig.s.settle(&rig.t);
    let snap = rig.s.history();
    let got = snap
        .total_rows(37, &mut BlockCache::new(DEFAULT_CACHE_BYTES))
        .unwrap();
    assert!(!got.exact);
    converge(&snap, 37, 4096);
    let got = snap
        .total_rows(37, &mut BlockCache::new(DEFAULT_CACHE_BYTES))
        .unwrap();
    assert!(got.exact);
    assert_eq!(got.rows, reference_total(&snap, 37));
}
