//! Charset state and mapping. Key mutations: DEC special starting at 0x5F; single shift not consumed;
//! mapping scalars above 0xFF.

use crate::engine::charset::{map_scalar, CharsetState};
use crate::parser::{CharsetId, CharsetOp, GSlot};

#[test]
fn dec_special_maps_exactly_0x60_to_0x7e() {
    let expected = [
        '\u{25C6}', '\u{2592}', '\u{2409}', '\u{240C}', '\u{240D}', '\u{240A}', '\u{00B0}',
        '\u{00B1}', '\u{2424}', '\u{240B}', '\u{2518}', '\u{2510}', '\u{250C}', '\u{2514}',
        '\u{253C}', '\u{23BA}', '\u{23BB}', '\u{2500}', '\u{23BC}', '\u{23BD}', '\u{251C}',
        '\u{2524}', '\u{2534}', '\u{252C}', '\u{2502}', '\u{2264}', '\u{2265}', '\u{03C0}',
        '\u{2260}', '\u{00A3}', '\u{00B7}',
    ];
    for (i, want) in expected.iter().enumerate() {
        let c = char::from(0x60u8 + u8::try_from(i).unwrap());
        assert_eq!(map_scalar(CharsetId::DecSpecial, c), *want, "{c:?}");
    }
    assert_eq!(
        map_scalar(CharsetId::DecSpecial, '_'),
        '_',
        "mutation: 0x5F mapped"
    );
    assert_eq!(map_scalar(CharsetId::DecSpecial, 'a'), '\u{2592}');
    assert_eq!(map_scalar(CharsetId::DecSpecial, '\u{7F}'), '\u{7F}');
}

#[test]
fn british_maps_only_the_hash_and_ascii_maps_nothing() {
    assert_eq!(map_scalar(CharsetId::British, '#'), '\u{A3}');
    assert_eq!(map_scalar(CharsetId::British, 'a'), 'a');
    assert_eq!(map_scalar(CharsetId::Ascii, '#'), '#');
}

#[test]
fn scalars_above_0xff_are_never_remapped() {
    for c in ['\u{100}', '\u{2592}', '\u{1F600}', '\u{10FFFF}'] {
        assert_eq!(map_scalar(CharsetId::DecSpecial, c), c);
        assert_eq!(map_scalar(CharsetId::British, c), c);
    }
}

#[test]
fn shift_out_and_in_lock_g1_and_g0() {
    let mut s = CharsetState::default();
    s.apply(CharsetOp::Designate {
        slot: GSlot::G1,
        set: CharsetId::DecSpecial,
    });
    assert_eq!(s.resolve_for_print(), CharsetId::Ascii);
    s.shift_out();
    assert_eq!(s.resolve_for_print(), CharsetId::DecSpecial);
    s.shift_in();
    assert_eq!(s.resolve_for_print(), CharsetId::Ascii);
}

#[test]
fn a_single_shift_applies_to_one_print_only() {
    let mut s = CharsetState::default();
    s.apply(CharsetOp::Designate {
        slot: GSlot::G2,
        set: CharsetId::British,
    });
    s.apply(CharsetOp::Single(GSlot::G2));
    assert_eq!(s.resolve_for_print(), CharsetId::British);
    assert_eq!(
        s.resolve_for_print(),
        CharsetId::Ascii,
        "mutation: not consumed"
    );
}

#[test]
fn locking_gr_does_not_change_gl() {
    let mut s = CharsetState::default();
    s.apply(CharsetOp::Lock {
        gl: false,
        slot: GSlot::G3,
    });
    assert_eq!(s.resolve_for_print(), CharsetId::Ascii);
    assert_eq!(s, {
        let mut t = CharsetState::default();
        t.apply(CharsetOp::Lock {
            gl: false,
            slot: GSlot::G3,
        });
        t
    });
}

#[test]
fn prints_ascii_exactly_when_resolving_gives_ascii_and_changes_nothing() {
    use CharsetId::{Ascii, British, DecSpecial};
    let slots = [GSlot::G0, GSlot::G1, GSlot::G2, GSlot::G3];
    let singles = [None].into_iter().chain(slots.map(Some));
    let mut seen = [0u32; 2];
    for single in singles {
        for gl in slots {
            for combo in 0..81_usize {
                let mut st = CharsetState::default();
                let mut rest = combo;
                for slot in slots {
                    let set = [Ascii, British, DecSpecial][rest % 3];
                    rest /= 3;
                    st.apply(CharsetOp::Designate { slot, set });
                }
                st.apply(CharsetOp::Lock { gl: true, slot: gl });
                if let Some(slot) = single {
                    st.apply(CharsetOp::Single(slot));
                }
                let mut probe = st;
                let want = probe.resolve_for_print() == Ascii && probe == st;
                assert_eq!(st.prints_ascii(), want, "{st:?}");
                seen[usize::from(want)] += 1;
            }
        }
    }
    assert!(seen[0] > 0 && seen[1] > 0);
}
