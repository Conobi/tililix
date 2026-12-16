//! The lazy colour carriers (`iter()`), then the colour decoders.

use super::{decode, decode_st};
use crate::parser::action::{
    Action, ColourOp, DynSlot, DynamicItems, PaletteItems, PaletteResetItems,
};
use crate::parser::event::Terminator;
use crate::parser::osc::colour::ColourRequest::{self, Query, Set};
use crate::parser::osc::colour::PaletteReset::{self, All, Index};
use crate::parser::protocol::Rgb;
use crate::parser::registry::Skip;

const RED: Rgb = Rgb { r: 255, g: 0, b: 0 };
const BLUE: Rgb = Rgb { r: 0, g: 0, b: 255 };
const WHITE: Rgb = Rgb {
    r: 255,
    g: 255,
    b: 255,
};

fn pal(payload: &[u8]) -> Vec<(u8, ColourRequest)> {
    PaletteItems::new(payload, Terminator::Bel)
        .iter()
        .map(|i| (i.index, i.request))
        .collect()
}

fn dynamic(first: DynSlot, payload: &[u8]) -> Vec<(DynSlot, ColourRequest)> {
    DynamicItems::new(first, payload, Terminator::Bel)
        .iter()
        .map(|i| (i.slot, i.request))
        .collect()
}

fn reset(payload: &[u8]) -> Vec<PaletteReset> {
    PaletteResetItems::new(payload).iter().collect()
}

#[test]
fn palette_pairs_in_order() {
    assert_eq!(pal(b"1;rgb:ff/00/00"), [(1, Set(RED))]);
    assert_eq!(pal(b"1;?"), [(1, Query)]);
    assert_eq!(
        pal(b"0;#fff;15;?;255;red"),
        [(0, Set(WHITE)), (15, Query), (255, Set(RED))]
    );
    assert_eq!(pal(b"001;red"), [(1, Set(RED))]);
    assert_eq!(pal(b"1; red "), [(1, Set(RED))]);
}

#[test]
fn palette_stops_at_first_bad_pair() {
    assert_eq!(pal(b"1;red;2"), [(1, Set(RED))]); // odd item count
    assert_eq!(pal(b"1;red;2;nosuch;3;blue"), [(1, Set(RED))]); // bad specification
    assert_eq!(pal(b"1;red;x;blue;3;blue"), [(1, Set(RED))]); // bad index
    assert_eq!(pal(b"1 ;red"), []);
    assert_eq!(pal(b"+1;red"), []); // a deliberate difference from libghostty
    assert_eq!(pal(b"1;?x"), []);
    assert_eq!(pal(b""), []);
    assert_eq!(pal(b";;;"), []);
}

#[test]
fn palette_special_indexes() {
    // 256..=260 are bold..italic: consumed, validated, ignored; the list goes on.
    assert_eq!(pal(b"256;red;1;blue"), [(1, Set(BLUE))]);
    assert_eq!(pal(b"260;red;1;blue"), [(1, Set(BLUE))]);
    assert_eq!(pal(b"256;nosuch;1;blue"), []); // the specification is still checked
                                               // 261 and up stop the list, 512 and up do not even parse.
    assert_eq!(pal(b"261;red;1;blue"), []);
    assert_eq!(pal(b"511;red;1;blue"), []);
    assert_eq!(pal(b"512;red;1;blue"), []);
    assert_eq!(pal(b"99999999999;red"), []);
}

#[test]
fn palette_empty_tokens_collapse() {
    assert_eq!(pal(b";;1;;red;;"), [(1, Set(RED))]);
}

#[test]
fn palette_300_pairs_yield_256() {
    let payload: String = (0..300)
        .map(|i| format!("{i};#000"))
        .collect::<Vec<_>>()
        .join(";");
    let items = pal(payload.as_bytes());
    assert_eq!(items.len(), 256);
    assert_eq!(items.last().map(|i| i.0), Some(255));
}

#[test]
fn palette_item_count_is_bounded_by_the_payload() {
    // n items need 2n tokens and 2n - 1 separators: n <= (len + 1) / 4.
    for payload in [&b"0;?;0;?"[..], b"0;?;0;?;", b";;0;?;;;0;?;;", b"0;?"] {
        assert!(pal(payload).len() <= (payload.len() + 1) / 4, "{payload:?}");
    }
    let full = "0;?;".repeat(1536);
    assert_eq!(pal(full.as_bytes()).len(), 1536);
}

#[test]
fn dynamic_slots_advance_and_end() {
    use DynSlot::*;
    assert_eq!(
        dynamic(Foreground, b"rgb:ff/00/00"),
        [(Foreground, Set(RED))]
    );
    assert_eq!(
        dynamic(Foreground, b"red;blue"),
        [(Foreground, Set(RED)), (Background, Set(BLUE))]
    );
    assert_eq!(
        dynamic(Cursor, b"?;?"),
        [(Cursor, Query), (PointerForeground, Query)]
    );
    assert_eq!(
        dynamic(Foreground, b"?;red"),
        [(Foreground, Query), (Background, Set(RED))]
    );
    // From the highlight background three slots are left; the fourth value is dropped.
    assert_eq!(
        dynamic(HighlightBackground, b"red;red;red;red"),
        [
            (HighlightBackground, Set(RED)),
            (TekCursor, Set(RED)),
            (HighlightForeground, Set(RED))
        ]
    );
    let ten = "red;".repeat(11);
    assert_eq!(dynamic(Foreground, ten.as_bytes()).len(), 10);
}

#[test]
fn dynamic_stops_at_first_bad_value() {
    use DynSlot::*;
    assert_eq!(
        dynamic(Foreground, b"red;nosuch;blue"),
        [(Foreground, Set(RED))]
    );
    assert_eq!(dynamic(Foreground, b";;red"), [(Foreground, Set(RED))]);
    assert_eq!(dynamic(Foreground, b""), []);
    assert_eq!(dynamic(Foreground, b"nosuch"), []);
}

#[test]
fn reset_lists() {
    assert_eq!(reset(b""), [All]);
    assert_eq!(reset(b"1"), [Index(1)]);
    assert_eq!(reset(b"1;2;3"), [Index(1), Index(2), Index(3)]);
    assert_eq!(reset(b"255"), [Index(255)]);
    assert_eq!(reset(b";;"), [All]);
    // libghostty skips what it cannot read, and resets everything if nothing was readable.
    assert_eq!(reset(b"x"), [All]);
    assert_eq!(reset(b"x;5"), [Index(5)]);
    assert_eq!(reset(b"1;;x;300;2"), [Index(1), Index(2)]);
    assert_eq!(reset(b"261"), [All]);
    assert_eq!(reset(b"512"), [All]);
}

#[test]
fn reset_special_target_does_not_reset_all() {
    assert_eq!(reset(b"256"), []);
    assert_eq!(reset(b"260;1"), [Index(1)]);
}

#[test]
fn iterators_are_fused() {
    let mut p = PaletteItems::new(b"1;red;2;nosuch;3;blue", Terminator::Bel).iter();
    assert!(p.next().is_some());
    assert!(p.next().is_none());
    assert!(p.next().is_none());
    let mut r = PaletteResetItems::new(b"").iter();
    assert_eq!(r.next(), Some(All));
    assert_eq!(r.next(), None);
    assert_eq!(r.next(), None);
}

#[test]
fn decoders_refuse_lists_without_a_first_item() {
    for (n, payload) in [
        (4u16, &b""[..]),
        (4, b"1"),
        (4, b"x;red"),
        (4, b"1;nosuch"),
        (10, b""),
        (10, b"nosuch"),
        (13, b";;"),
        (19, b"?x"),
    ] {
        assert_eq!(
            decode(n, payload),
            Err(Skip::Malformed),
            "OSC {n} {payload:?}"
        );
    }
    assert!(decode(4, b"1;red;junk").is_ok()); // the first item is good; the list is cut later
    assert!(decode(104, b"x").is_ok());
    assert!(decode(104, b"").is_ok());
}

#[test]
fn terminator_is_carried() {
    assert_eq!(
        decode_st(4, b"1;?"),
        Ok(Action::Colour(ColourOp::Palette(PaletteItems::new(
            b"1;?",
            Terminator::St
        ))))
    );
    assert_eq!(
        decode(11, b"?"),
        Ok(Action::Colour(ColourOp::Dynamic(DynamicItems::new(
            DynSlot::Background,
            b"?",
            Terminator::Bel
        ))))
    );
}

#[test]
fn dynamic_slot_follows_the_number() {
    for n in 10..=19u16 {
        let slot = DynSlot::from_offset(u8::try_from(n - 10).unwrap()).unwrap();
        assert_eq!(
            decode(n, b"red"),
            Ok(Action::Colour(ColourOp::Dynamic(DynamicItems::new(
                slot,
                b"red",
                Terminator::Bel
            )))),
            "OSC {n}"
        );
        assert_eq!(
            decode(n + 100, b""),
            Ok(Action::Colour(ColourOp::DynamicReset(slot))),
            "OSC {}",
            n + 100
        );
    }
}

#[test]
fn dynamic_reset_takes_no_arguments() {
    assert_eq!(decode(110, b";;"), decode(110, b""));
    assert_eq!(decode(110, b"x"), Err(Skip::Malformed));
    assert_eq!(decode(112, b"1"), Err(Skip::Malformed));
    assert_eq!(decode(119, b"?"), Err(Skip::Malformed));
}

#[test]
fn separator_flood_yields_nothing() {
    let flood = ";".repeat(6144);
    assert_eq!(decode(4, flood.as_bytes()), Err(Skip::Malformed));
    assert_eq!(decode(10, flood.as_bytes()), Err(Skip::Malformed));
    assert_eq!(pal(flood.as_bytes()), []);
    assert_eq!(reset(flood.as_bytes()), [All]);
}
