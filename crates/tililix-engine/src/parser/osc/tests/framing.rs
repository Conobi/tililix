//! Every string slot is used by a row, and the stream OSCs reach no sub-parser.

use crate::parser::kinds::{Handling, StrKind, STR_KINDS};
use crate::parser::registry::REGISTRY;
use crate::parser::SeqKind;

#[test]
fn every_string_kind_is_reached_by_a_row() {
    assert_eq!(STR_KINDS, 13, "a slot was added or `OscProgress` came back");
    for kind in StrKind::ALL {
        let used = REGISTRY.iter().any(
            |d| matches!(d.handling, Some(Handling::Small(k) | Handling::Stream(k)) if k == kind),
        );
        assert!(used, "no registry row uses the {} slot", kind.name());
    }
}

#[test]
fn stream_oscs_never_reach_a_sub_parser() {
    // Their rows answer from the registry (`Unknown`): the stream events bypass `decode_osc`.
    for number in [52u16, 1337, 5522] {
        let def = REGISTRY
            .iter()
            .find(|d| d.kind == SeqKind::Osc && d.final_or_number == number)
            .expect("row");
        assert!(
            matches!(def.handling, Some(Handling::Stream(_))),
            "OSC {number}"
        );
    }
}
