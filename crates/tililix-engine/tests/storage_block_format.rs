//! Block format primitives: varints, line flags, attribute bits.

use tililix_engine::storage::block::varint::{encode_varint, read_varint};
use tililix_engine::storage::block::{LineFlags, MAX_BLOCK_PAYLOAD_BYTES, SEAL_PAYLOAD_BYTES};
use tililix_engine::storage::Attrs;

fn enc(v: u32) -> Vec<u8> {
    let mut out = Vec::new();
    encode_varint(v, &mut out);
    out
}

/// Catches: accepting a sixth continuation byte, or an overlong zero (`0x80 0x00`).
#[test]
fn varints_round_trip_and_reject_non_canonical_forms() {
    for v in [
        0_u32,
        1,
        127,
        128,
        16_383,
        16_384,
        u32::MAX,
        0x0FFF_FFFF,
        0x1000_0000,
    ] {
        let bytes = enc(v);
        assert_eq!(read_varint(&bytes), Some((v, bytes.len())), "value {v}");
    }
    assert_eq!(read_varint(&[0x80, 0x00]), None, "overlong zero");
    assert_eq!(read_varint(&[0x81, 0x00]), None, "overlong one");
    assert_eq!(
        read_varint(&[0xFF, 0xFF, 0xFF, 0xFF, 0x1F]),
        None,
        "bits above 32"
    );
    assert_eq!(
        read_varint(&[0x80, 0x80, 0x80, 0x80, 0x80, 0x01]),
        None,
        "six bytes"
    );
    assert_eq!(read_varint(&[]), None);
    assert_eq!(read_varint(&[0x80]), None, "truncated");
}

#[test]
fn the_limits_are_ordered_so_a_seal_always_fits() {
    const { assert!(SEAL_PAYLOAD_BYTES < MAX_BLOCK_PAYLOAD_BYTES) };
    assert_eq!(MAX_BLOCK_PAYLOAD_BYTES, 1_310_720);
}

#[test]
fn line_flags_pack_the_prompt_in_two_bits() {
    let f = LineFlags::empty().with_prompt(2).with(LineFlags::ASCII);
    assert_eq!(f.prompt(), 2);
    assert!(f.has(LineFlags::ASCII) && !f.has(LineFlags::CONTINUES));
    assert_eq!(LineFlags::from_bits(f.bits()), Some(f));
    assert_eq!(LineFlags::from_bits(0x8000), None, "reserved bit");
    assert_eq!(
        LineFlags::from_bits(0x18),
        None,
        "prompt value 3 is reserved"
    );
}

/// Catches: `from_bits` accepting an underline kind above 5 or a reserved bit.
#[test]
fn attrs_round_trip_through_bits_and_reject_reserved_values() {
    let a = Attrs::default().with_bold(true).with_overline(true);
    assert_eq!(Attrs::from_bits(a.bits()), Some(a));
    assert_eq!(Attrs::from_bits(0x0800), None, "reserved flag");
    assert_eq!(Attrs::from_bits(6 << 3), None, "underline kind 6");
    assert!(Attrs::from_bits(5 << 3).is_some());
}
