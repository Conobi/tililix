//! The table builder on synthetic words: a lookup round trip, the layout choice, the limits
//! and the header.

use xtask::tables::{
    best, build, parse_header, render, Header, TableError, BUDGET_BYTES, CODE_POINTS,
};

/// Some words with structure at several scales: runs, a few outliers and repeated blocks.
#[allow(clippy::unusual_byte_groupings, reason = "fields of a packed word")]
fn words() -> Vec<u16> {
    (0..CODE_POINTS)
        .map(|i| match i {
            0x41..=0x5A => 1,
            0x300..=0x36F => 0b100,
            0x4E00..=0x9FFF => 2,
            0x1F300..=0x1F64F => 0b1_00001_0_10,
            _ if i % 4099 == 0 => 7,
            _ => 1,
        })
        .collect()
}

#[test]
fn every_block_size_looks_up_every_code_point_unchanged() {
    let words = words();
    for shift in 5..=9 {
        let tables = build(&words, shift).expect("build");
        for cp in (0..CODE_POINTS).step_by(7).chain([0, CODE_POINTS - 1]) {
            assert_eq!(tables.get(cp), words[cp], "shift {shift}, cp {cp:#X}");
        }
    }
}

#[test]
fn identical_blocks_share_one_entry() {
    let flat = vec![1_u16; CODE_POINTS];
    let tables = build(&flat, 8).expect("build");
    assert_eq!(tables.stage3, [1]);
    assert_eq!(tables.stage2.len(), 256, "one block of 256 entries");
    assert_eq!(tables.stage1.len(), CODE_POINTS / 256);
    assert!(tables.stage1.iter().all(|&b| b == 0));
}

#[test]
fn best_picks_the_smallest_layout_and_prefers_larger_blocks_on_a_tie() {
    let words = words();
    let chosen = best(&words).expect("best");
    for shift in 5..=9 {
        let other = build(&words, shift).expect("build");
        assert!(chosen.byte_size() <= other.byte_size(), "shift {shift}");
    }
    let flat = vec![1_u16; CODE_POINTS];
    assert_eq!(
        best(&flat).expect("best").shift,
        9,
        "ties go to the larger block"
    );
}

#[test]
fn more_than_256_distinct_words_are_refused() {
    let many: Vec<u16> = (0..CODE_POINTS).map(|i| (i % 300) as u16).collect();
    assert_eq!(build(&many, 8), Err(TableError::TooManyValues));
}

#[test]
fn the_wrong_number_of_words_is_refused() {
    assert_eq!(build(&[1, 2, 3], 8), Err(TableError::WrongLength(3)));
}

#[test]
fn rendering_is_deterministic_and_carries_the_header() {
    let tables = best(&words()).expect("best");
    let header = Header {
        unicode: "18.0.0".into(),
        icu_properties: "2.4.0".into(),
        derive_sha256: "aa".into(),
        emoji_vs_sha256: "bb".into(),
        assigned: 12345,
    };
    let first = render(&tables, &header);
    assert_eq!(first, render(&tables, &header));
    assert_eq!(parse_header(&first), Some(header));
    assert!(first.contains(&format!(
        "pub(super) const BLOCK_SHIFT: u32 = {};",
        tables.shift
    )));
    assert!(first.contains(&format!(
        "pub(super) static STAGE1: [u16; {}] = [",
        tables.stage1.len()
    )));
    assert!(first.contains(&format!(
        "pub(super) static STAGE2: [u8; {}] = [",
        tables.stage2.len()
    )));
    assert!(first.contains(&format!(
        "pub(super) static STAGE3: [u16; {}] = [",
        tables.stage3.len()
    )));
    assert_eq!(BUDGET_BYTES, 65_536);
}
