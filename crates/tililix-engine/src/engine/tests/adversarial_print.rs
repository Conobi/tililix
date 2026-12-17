//! Hostile streams. Key mutations: an unclamped count, a REP budget not decremented, a cluster cap not checked,
//! a wrap flag or pen background surviving a clear, a wide pair torn by an edit.

use crate::engine::rig::Rig;

fn filled(rows: u16, cols: u16) -> Rig {
    let mut rig = Rig::new(rows, cols);
    for r in 0..rows {
        rig.feed(format!("\x1b[{};1H", r + 1).as_bytes());
        rig.feed("a世b世世c".repeat(usize::from(cols) / 6 + 1).as_bytes());
    }
    rig.feed(b"\x1b[H");
    rig
}

#[test]
fn every_edit_with_the_largest_count_leaves_a_valid_terminal() {
    // Key mutation: a count reaches a loop or a grid call unclamped.
    for seq in [
        "\x1b[65535@",
        "\x1b[65535P",
        "\x1b[65535X",
        "\x1b[65535L",
        "\x1b[65535M",
        "\x1b[65535S",
        "\x1b[65535T",
        "\x1b[65535'}",
        "\x1b[65535'~",
        "\x1b[65535b",
        "\x1b[65535J",
        "\x1b[65535K",
    ] {
        for (rows, cols) in [(3, 7), (24, 80)] {
            let mut rig = filled(rows, cols);
            rig.feed(b"\x1b[2;3H");
            rig.feed(seq.as_bytes());
            assert_eq!(rig.invariants(), Ok(()), "{seq:?} on {rows}x{cols}");
        }
    }
}

#[test]
fn wide_pairs_survive_every_edit_at_every_column() {
    // Key mutation: an erase, shift or insert splits a pair and leaves an orphan half.
    let edits = ["@", "P", "X", "K", "L", "M", "'}", "'~", "S", "T"];
    let margins = ["", "\x1b[?69h\x1b[2;5s\x1b[2;3r"];
    for setup in margins {
        for edit in edits {
            for n in [1u16, 2, 3, 9] {
                for col in 1..=7u16 {
                    let mut rig = filled(4, 7);
                    rig.feed(setup.as_bytes());
                    rig.feed(format!("\x1b[2;{col}H\x1b[{n}{edit}").as_bytes());
                    assert_eq!(
                        rig.invariants(),
                        Ok(()),
                        "{setup:?} CSI {n}{edit} at column {col}"
                    );
                }
            }
        }
    }
}

/// Cells on the visible screen after `reps` REPs of 65535 on a 4 x 300 grid, then a clear, `y` and one more REP.
fn filled_after_rep_flood(reps: usize) -> usize {
    let mut rig = Rig::new(4, 300);
    let mut bytes = b"x".to_vec();
    for _ in 0..reps {
        bytes.extend_from_slice(b"\x1b[65535b");
    }
    bytes.extend_from_slice(b"\x1b[2J\x1b[Hy\x1b[65535b");
    rig.feed(&bytes);
    assert_eq!(rig.invariants(), Ok(()));
    rig.rows_text().iter().map(|r| r.chars().count()).sum()
}

#[test]
fn rep_flood_stays_bounded_by_bytes_fed() {
    // Key mutation: the allowance is not spent. A fresh bucket lets the REP after the clear fill the 1,200
    // cells of the screen (1,036 cells after the scroll); after a flood it earns only 64 cells per byte of its own `CSI 65535 b`
    // (8 bytes), and `y` is the first cell.
    assert_eq!(filled_after_rep_flood(0), 1036);
    // One REP leaves 169 of the 2,104-cell cap, which the next one adds to its 512.
    assert_eq!(filled_after_rep_flood(1), 1 + 169 + 512);
    assert_eq!(filled_after_rep_flood(2000), 1 + 512);
}

#[test]
fn a_combining_flood_stays_in_one_capped_cluster() {
    // Key mutation: the cluster cap is not checked.
    let mut rig = Rig::new(2, 8);
    let mut bytes = b"e".to_vec();
    for _ in 0..100_000 {
        bytes.extend_from_slice("\u{301}".as_bytes());
    }
    rig.feed(&bytes);
    assert_eq!(rig.rows_text()[0].chars().count(), 65);
    assert_eq!(rig.cursor(), (0, 1, false));
    assert_eq!(rig.invariants(), Ok(()));
}

#[test]
fn clusters_split_across_feeds_equal_one_feed() {
    let text = "ae\u{301}\u{1F468}\u{200D}\u{1F469}\u{2764}\u{FE0F}世b";
    let mut whole = Rig::new(3, 6);
    whole.feed(text.as_bytes());
    for split in 1..text.len() {
        let mut rig = Rig::new(3, 6);
        rig.feed(&text.as_bytes()[..split]);
        rig.feed(&text.as_bytes()[split..]);
        assert_eq!(rig.snapshot(), whole.snapshot(), "split at byte {split}");
    }
}

#[test]
fn the_pen_background_does_not_outlive_a_soft_reset() {
    let mut rig = Rig::new(2, 6);
    rig.feed(b"\x1b[44m\x1b[!p\x1b[2K");
    assert_eq!(rig.bg(0, 2), crate::storage::Color::Default);
}

#[test]
fn wrap_flags_do_not_leak_across_clears_and_scrolls() {
    let mut rig = Rig::new(3, 4);
    rig.feed(b"abcdefghij");
    assert!(rig.row_wrapped(0));
    rig.feed(b"\x1b[2J\x1b[Hxy");
    assert!(
        (0..3).all(|r| !rig.row_wrapped(r)),
        "ED 2 resets every row's flags"
    );
    let mut rig = Rig::new(3, 4);
    rig.feed(b"abcdefghijkl\x1b[H\x1b[3S");
    assert!(
        (0..3).all(|r| !rig.row_wrapped(r)),
        "rows scrolled in are fresh"
    );
    rig.feed(b"xy\x1b[1;1H\x1b[2K");
    assert!(!rig.row_wrapped(0));
}

#[test]
fn tiny_grids_never_loop_or_tear() {
    // Key mutation: a wide scalar with no room retries forever.
    let text = "世a\u{301}世世\u{2764}\u{FE0F}bc世d".repeat(20);
    for (rows, cols) in [(1, 1), (1, 2), (2, 1), (2, 2), (1, 3)] {
        let mut rig = Rig::new(rows, cols);
        rig.feed(text.as_bytes());
        rig.feed(b"\x1b[5b\x1b[3@\x1b[2P\x1b[L\x1b[M\x1b[2J");
        assert_eq!(rig.invariants(), Ok(()), "{rows}x{cols}");
    }
}

#[test]
fn a_style_flood_degrades_without_growth() {
    // Key mutation: the printer keeps its own style store, or a refused style panics.
    let mut rig = Rig::new(4, 20);
    rig.set_history(false);
    let mut bytes = Vec::new();
    for i in 0..70_000u32 {
        bytes.extend_from_slice(
            format!("\x1b[38;2;{};{};{}mx", i % 256, (i / 256) % 256, i / 65536).as_bytes(),
        );
    }
    rig.feed(&bytes);
    assert_eq!(rig.invariants(), Ok(()));
}

#[test]
fn print_freeze_clusters_round_trip_across_soft_wraps() {
    // Key mutation: a soft wrap splits a cluster, or a scalar is lost when the rows freeze.
    use crate::storage::{MAX_CLUSTER_BYTES, MAX_CLUSTER_SCALARS};
    use crate::unicode::{ClusterLimits, ClusterScan, ScanStep};
    let alphabet = [
        'a',
        'x',
        'e',
        '\u{301}',
        '世',
        '\u{1F468}',
        '\u{200D}',
        '\u{1F469}',
        '\u{2764}',
        '\u{FE0F}',
        '\u{1F1E6}',
        '\u{1F1E7}',
        '\u{231A}',
        '\u{FE0E}',
    ];
    let limits = ClusterLimits {
        max_scalars: MAX_CLUSTER_SCALARS,
        max_bytes: MAX_CLUSTER_BYTES,
    };
    let mut state = 11u64;
    for width in 2..=40u16 {
        let mut text = String::from("a");
        for _ in 0..120 {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            text.push(alphabet[usize::try_from(state >> 33).unwrap_or(0) % alphabet.len()]);
        }
        let mut rig = Rig::new(3, width);
        rig.feed(b"\x1b[?2027h");
        rig.feed(text.as_bytes());
        rig.feed(b"\x1b[22J");
        // What the printer stores: a scalar the scan ignores (a selector on a base without a variation
        // sequence) is not part of any cell, so it is left out here too.
        let mut want = String::new();
        let mut scan: Option<ClusterScan> = None;
        for c in text.chars() {
            let step = scan.as_mut().map(|s| s.push(u32::from(c)));
            match step {
                Some(ScanStep::Ignore | ScanStep::Full) => {}
                Some(ScanStep::Join(_)) => want.push(c),
                Some(ScanStep::Break) | None => {
                    scan = Some(ClusterScan::start(u32::from(c), limits));
                    want.push(c);
                }
            }
        }
        let got = rig.history_lines().join("");
        assert_eq!(got.trim_end(), want.trim_end(), "width {width}");
        assert_eq!(rig.invariants(), Ok(()), "width {width}");
    }
}

#[test]
fn text_while_the_status_line_is_selected_never_reaches_the_screen() {
    let mut rig = Rig::new(2, 6);
    rig.feed(b"\x1b[1$}hidden\x1b[0$}");
    assert_eq!(rig.rows_text(), ["", ""]);
}

#[test]
fn rep_under_insert_mode_is_split_invariant() {
    // Key mutation: the REP allowance depends on the length of the feed call. Pinned from a fuzz failure: a
    // 2 x 11 grid, `a`, IRM on, then a REP of 65535, cut inside the IRM sequence.
    let bytes = b"a\x1b[4h\x1b[65535b";
    for cut in 0..=bytes.len() {
        let mut whole = Rig::new(2, 11);
        whole.set_history(false);
        whole.feed(bytes);
        let mut split = Rig::new(2, 11);
        split.set_history(false);
        split.feed(&bytes[..cut]);
        split.feed(&bytes[cut..]);
        assert!(split.snapshot() == whole.snapshot(), "cut at {cut}");
    }
}

#[test]
fn rep_is_split_invariant_on_a_wide_grid_where_a_small_feed_cannot_cover_a_screen() {
    // Key mutation: as above, without IRM: a 50 x 200 screen is more than a one-byte feed's allowance.
    let bytes = b"ab\x1b[65535b\x1b[3;3Hz\x1b[40000b\x1b[?7lq\x1b[9999b";
    let mut whole = Rig::new(50, 200);
    whole.set_history(false);
    whole.feed(bytes);
    for cut in 0..=bytes.len() {
        let mut split = Rig::new(50, 200);
        split.set_history(false);
        split.feed(&bytes[..cut]);
        split.feed(&bytes[cut..]);
        assert!(split.snapshot() == whole.snapshot(), "cut at {cut}");
    }
    let mut bytewise = Rig::new(50, 200);
    bytewise.set_history(false);
    for b in bytes {
        bytewise.feed(std::slice::from_ref(b));
    }
    assert!(bytewise.snapshot() == whole.snapshot(), "byte at a time");
}
