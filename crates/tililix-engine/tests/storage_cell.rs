//! The 8-byte cell: layout, emptiness and the flag bits.

use tililix_engine::storage::{Cell, CellFlags, Content, Semantic, StyleId, Wide};

const WIDES: [Wide; 4] = [Wide::Narrow, Wide::Wide, Wide::SpacerTail, Wide::SpacerHead];
const SEMANTICS: [Semantic; 4] = [
    Semantic::None,
    Semantic::Prompt,
    Semantic::Input,
    Semantic::Output,
];

#[test]
fn cell_is_8_bytes_and_zero_is_empty() {
    assert_eq!(std::mem::size_of::<Cell>(), 8);
    assert_eq!(Cell::default(), Cell::EMPTY);
    assert_eq!(Cell::EMPTY.content().bits(), 0);
    assert_eq!(Cell::EMPTY.flags().bits(), 0);
    assert_eq!(Cell::EMPTY.style(), StyleId::DEFAULT);
    assert_eq!(Cell::EMPTY.scalar(), None);
    assert_eq!(Cell::EMPTY.cluster_index(), None);
    assert_eq!(Cell::EMPTY.wide(), Wide::Narrow);
    assert_eq!(Cell::EMPTY.semantic(), Semantic::None);
    assert!(!Cell::EMPTY.protected());
}

#[test]
fn a_scalar_cell_reads_back_for_every_plane() {
    for ch in ['a', 'é', '\u{FFFF}', '😀', '\u{10FFFF}'] {
        let cell = Cell::new(Content::scalar(ch), StyleId::DEFAULT, CellFlags::default());
        assert_eq!(cell.scalar(), Some(ch));
        assert_eq!(cell.cluster_index(), None);
    }
}

#[test]
fn nul_is_the_empty_content() {
    assert_eq!(Content::scalar('\0'), Content::EMPTY);
}

#[test]
fn a_cluster_cell_reads_back_and_the_tag_bit_is_refused_as_an_index() {
    let content = Content::cluster(7).expect("7 fits in 31 bits");
    let cell = Cell::new(content, StyleId::DEFAULT, CellFlags::default());
    assert_eq!(cell.cluster_index(), Some(7));
    assert_eq!(cell.scalar(), None);
    assert!(Content::cluster(0x8000_0000).is_none());
    assert_eq!(
        Content::cluster(0x7FFF_FFFF).and_then(Content::cluster_index),
        Some(0x7FFF_FFFF)
    );
}

#[test]
fn every_flag_combination_round_trips() {
    for wide in WIDES {
        for semantic in SEMANTICS {
            for protected in [false, true] {
                let flags = CellFlags::new(wide, semantic, protected);
                assert_eq!(flags.wide(), wide);
                assert_eq!(flags.semantic(), semantic);
                assert_eq!(flags.protected(), protected);
                assert_eq!(CellFlags::from_bits(flags.bits()), Some(flags));
                assert_eq!(flags.bits() & !0b1_1111, 0, "reserved bits must stay zero");
            }
        }
    }
}

#[test]
fn reserved_flag_bits_are_rejected() {
    for bit in 5..16 {
        assert_eq!(CellFlags::from_bits(1 << bit), None, "bit {bit}");
    }
}

#[test]
fn replacing_one_flag_field_keeps_the_others() {
    let flags = CellFlags::new(Wide::Wide, Semantic::Input, true);
    let narrowed = flags.with_wide(Wide::Narrow);
    assert_eq!(
        (narrowed.wide(), narrowed.semantic(), narrowed.protected()),
        (Wide::Narrow, Semantic::Input, true)
    );
    let unprotected = flags.with_protected(false);
    assert_eq!(
        (
            unprotected.wide(),
            unprotected.semantic(),
            unprotected.protected()
        ),
        (Wide::Wide, Semantic::Input, false)
    );
    let plain = flags.with_semantic(Semantic::None);
    assert_eq!(
        (plain.wide(), plain.semantic(), plain.protected()),
        (Wide::Wide, Semantic::None, true)
    );
}
