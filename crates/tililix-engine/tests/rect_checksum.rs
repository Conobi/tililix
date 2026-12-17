//! `Engine::rect_checksum`: the DECRQCRA sum read from the grid, vector by vector.
#![allow(clippy::arithmetic_side_effects, clippy::indexing_slicing)]

use tililix_engine::effects::{DrainBudget, Effects};
use tililix_engine::engine::{ChecksumFlags as F, Engine, EngineConfig, Rect};
use tililix_engine::storage::Size;

const POS: u8 = F::POSITIVE;
const NOATTR: u8 = F::NO_ATTRIBUTES;

fn engine(rows: u16, cols: u16) -> Engine {
    Engine::with_config(EngineConfig::new(
        Size { rows, cols },
        std::num::NonZeroU64::MIN,
    ))
    .expect("a small engine")
}

fn fed(rows: u16, cols: u16, bytes: &[u8]) -> Engine {
    let mut e = engine(rows, cols);
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    e.feed(bytes, &mut fx);
    e
}

fn rect(top: u16, left: u16, bottom: u16, right: u16) -> Rect {
    Rect {
        top,
        left,
        bottom,
        right,
    }
}

fn sum(e: &Engine, r: Rect, bits: u8) -> u16 {
    e.rect_checksum(r, F::from_bits(bits))
}

fn first_cell(bytes: &[u8], bits: u8) -> u16 {
    sum(&fed(4, 10, bytes), rect(0, 0, 0, 0), bits)
}

#[test]
fn rect_checksum_is_a_pure_read() {
    let mut e = fed(4, 10, b"ab\x1b[1mcd");
    let before = format!("{:?}", e.cursor());
    let r = rect(0, 0, 3, 9);
    let a = e.rect_checksum(r, F::default());
    let b = e.rect_checksum(r, F::default());
    assert_eq!(a, b);
    assert_eq!(
        before,
        format!("{:?}", e.cursor()),
        "a read moved the cursor"
    );
    assert_eq!(e.replies().count(), 0, "a checksum read queued a reply");
    e.consume_replies(0);
}

#[test]
fn decrqcra_and_xtchecksum_get_no_answer_from_the_product_engine() {
    let e = fed(4, 10, b"ab\x1b[7;1;1;1;2;5*y\x1b[#{");
    assert_eq!(e.replies().count(), 0);
    assert_ne!(sum(&e, rect(0, 0, 0, 1), 0), 0);
}

#[test]
fn a_letter_sums_its_ascii_value() {
    assert_eq!(first_cell(b"A", POS | NOATTR), 0x41);
}

#[test]
fn bold_adds_0x80() {
    assert_eq!(first_cell(b"\x1b[1mA", POS), 0xC1);
}

#[test]
fn each_attribute_has_its_bit() {
    for (sgr, bit) in [
        (&b"\x1b[4m"[..], 0x10u16),
        (b"\x1b[5m", 0x40),
        (b"\x1b[7m", 0x20),
        (b"\x1b[8m", 0x08),
    ] {
        let mut bytes = sgr.to_vec();
        bytes.push(b'A');
        assert_eq!(first_cell(&bytes, POS), 0x41 + bit, "{sgr:?}");
    }
}

#[test]
fn protected_adds_0x04() {
    assert_eq!(first_cell(b"\x1b[1\"qA", POS), 0x45);
}

#[test]
fn negative_flag_is_twos_complement() {
    assert_eq!(first_cell(b"A", NOATTR), 0u16.wrapping_sub(0x41));
}

#[test]
fn del_and_ff_count_nothing() {
    assert_eq!(first_cell(b"\xc3\xbf", POS | NOATTR), 0);
}

#[test]
fn latin1_high_range_masks_to_seven_bits() {
    assert_eq!(first_cell(b"\xc3\xa9", POS | NOATTR), 0x69);
}

#[test]
fn other_scalars_count_0x1b_unless_full() {
    let e = fed(4, 10, "\u{4E2D}".as_bytes());
    let r = rect(0, 0, 0, 1);
    assert_eq!(sum(&e, r, POS | NOATTR), 0x1B + 0x1B);
    assert_eq!(sum(&e, r, POS | NOATTR | F::FULL), 0x4E2D);
}

#[test]
fn undrawn_cells_count_only_with_no_trim_or_undrawn() {
    let e = engine(4, 10);
    let r = rect(0, 0, 0, 2);
    assert_eq!(sum(&e, r, POS | NOATTR), 0);
    assert_eq!(sum(&e, r, POS | NOATTR | F::NO_TRIM), 0x20 * 3);
    // Counted as spaces, but a plain space is still trimmed unless it opens the rectangle.
    assert_eq!(sum(&e, r, POS | NOATTR | F::UNDRAWN), 0x20);
}

#[test]
fn plain_space_counts_only_for_the_first_cell() {
    let e = fed(4, 10, b"a b");
    assert_eq!(sum(&e, rect(0, 0, 0, 2), POS | NOATTR), 0x61 + 0x62);
    assert_eq!(sum(&e, rect(0, 1, 0, 2), POS | NOATTR), 0x20 + 0x62);
}

#[test]
fn extended_style_space_counts() {
    let e = fed(4, 10, b"a\x1b[3m \x1b[0mb");
    assert_eq!(sum(&e, rect(0, 0, 0, 2), POS | NOATTR), 0x61 + 0x20 + 0x62);
}

#[test]
fn combining_marks_need_no_trim() {
    let e = fed(4, 10, "e\u{301}".as_bytes());
    let r = rect(0, 0, 0, 0);
    assert_eq!(sum(&e, r, POS | NOATTR), 0x65);
    assert_eq!(sum(&e, r, POS | NOATTR | F::NO_TRIM), 0x65 + 0x301);
    assert_eq!(sum(&e, r, POS | NOATTR | F::NO_TRIM | F::FULL), 0x65);
}

#[test]
fn rect_clamps_to_the_grid_and_empty_is_zero() {
    let e = fed(4, 10, b"hello");
    assert_eq!(
        sum(&e, rect(0, 0, 200, 200), POS),
        sum(&e, rect(0, 0, 3, 9), POS)
    );
    assert_ne!(sum(&e, rect(0, 0, 3, 9), POS), 0);
    assert_eq!(sum(&e, rect(2, 0, 1, 9), POS), 0);
    assert_eq!(sum(&e, rect(0, 5, 3, 4), POS), 0);
}
