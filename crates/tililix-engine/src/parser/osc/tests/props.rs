//! Properties over arbitrary input: totality, bounds, round trips.

use super::decode;
use crate::parser::action::{Action, DynSlot, DynamicItems, PaletteItems, PaletteResetItems};
use crate::parser::event::{Osc, Terminator};
use crate::parser::osc::meta::TITLE_MAX;
use crate::parser::osc::notify::percent;
use crate::parser::osc::spec::parse;
use crate::parser::protocol::{ProgressState, Rgb};
use crate::parser::registry::decode_osc;
use proptest::prelude::*;

proptest! {
    #[test]
    fn decoding_any_osc_is_total(
        number in 0u16..10_000,
        payload in proptest::collection::vec(any::<u8>(), 0..400),
        st in any::<bool>(),
    ) {
        let terminator = if st { Terminator::St } else { Terminator::Bel };
        match decode_osc(&Osc { number, payload: &payload, terminator }) {
            Ok(Action::Title(t)) => {
                prop_assert!(t.len() <= TITLE_MAX);
                prop_assert!(payload.starts_with(t.as_bytes()));
            }
            Ok(Action::Progress(
                ProgressState::Set(p) | ProgressState::Error(Some(p)) | ProgressState::Paused(Some(p)),
            )) => prop_assert!(p <= 100),
            Ok(Action::Hyperlink(Some(link))) => prop_assert!(link.uri.len() <= 8192),
            _ => {}
        }
    }

    #[test]
    fn title_cut_is_the_longest_prefix(text in "\\PC{0,1500}") {
        let Ok(Action::Title(t)) = decode(0, text.as_bytes()) else {
            return Err(TestCaseError::fail("no title"));
        };
        prop_assert!(text.starts_with(t));
        prop_assert!(t.len() <= 1024);
        if text.len() <= 1024 {
            prop_assert_eq!(t, text.as_str());
        } else {
            prop_assert!(t.len() > 1020, "a scalar is at most 4 bytes");
        }
    }

    #[test]
    fn colour_specifications_never_panic(bytes in proptest::collection::vec(any::<u8>(), 0..64)) {
        let _ = parse(&bytes);
    }

    #[test]
    fn hash_and_rgb_forms_round_trip(r in any::<u8>(), g in any::<u8>(), b in any::<u8>()) {
        let want = Some(Rgb::new(r, g, b));
        prop_assert_eq!(parse(format!("#{r:02x}{g:02x}{b:02x}").as_bytes()), want);
        prop_assert_eq!(parse(format!("rgb:{r:02x}/{g:02x}/{b:02x}").as_bytes()), want);
        // 16-bit channels built by repeating the byte scale back exactly.
        prop_assert_eq!(
            parse(format!("rgb:{r:02x}{r:02x}/{g:02x}{g:02x}/{b:02x}{b:02x}").as_bytes()),
            want
        );
    }

    #[test]
    fn palette_items_are_bounded_by_the_payload(payload in proptest::collection::vec(any::<u8>(), 0..300)) {
        let n = PaletteItems::new(&payload, Terminator::Bel).iter().count();
        prop_assert!(n <= (payload.len() + 1) / 4);
        let resets = PaletteResetItems::new(&payload).iter().count();
        prop_assert!(resets <= payload.len().div_ceil(2) + 1);
        let dynamic = DynamicItems::new(DynSlot::Foreground, &payload, Terminator::Bel).iter().count();
        prop_assert!(dynamic <= 10 && dynamic <= payload.len().div_ceil(2));
    }

    #[test]
    fn iterators_stay_fused(payload in proptest::collection::vec(any::<u8>(), 0..120)) {
        let mut p = PaletteItems::new(&payload, Terminator::Bel).iter();
        while p.next().is_some() {}
        prop_assert!(p.next().is_none());
        let mut r = PaletteResetItems::new(&payload).iter();
        while r.next().is_some() {}
        prop_assert!(r.next().is_none());
    }

    #[test]
    fn percent_is_the_clamped_decimal_value(value in any::<u64>()) {
        prop_assert_eq!(percent(value.to_string().as_bytes()), Some(u8::try_from(value.min(100)).unwrap()));
    }

    #[test]
    fn prompt_marks_are_total(payload in proptest::collection::vec(any::<u8>(), 0..80)) {
        if let Ok(Action::Prompt(m)) = decode(133, &payload) {
            prop_assert_eq!(
                m.continuation,
                matches!(m.prompt_line, Some(crate::parser::action::PromptLine::Continuation | crate::parser::action::PromptLine::Secondary))
            );
        }
    }
}
