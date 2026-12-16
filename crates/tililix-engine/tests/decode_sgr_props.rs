//! SGR iteration properties: composition, the stop rule, channels, termination and chunking.
#![allow(clippy::arithmetic_side_effects, clippy::indexing_slicing)]

use proptest::prelude::*;
use tililix_engine::parser::{
    Action, Decoder, Event, Flow, Parser, SepSet, SgrParams, Sink, ValidatedLimits,
};

/// One `Debug` text per attribute, capped so a regression that never ends fails.
fn texts(params: &[u16], colons: u32) -> Vec<String> {
    SgrParams::new(params, SepSet(colons))
        .iter()
        .take(200)
        .map(|attr| format!("{attr:?}"))
        .collect()
}

/// Codes that give one attribute when no colon is involved and that are not extended colours.
/// Written from the ECMA-48/xterm tables, not from the decoder.
fn known(code: u16) -> bool {
    matches!(
        code,
        0..=9 | 21..=25 | 27..=37 | 39..=47 | 49 | 53 | 55 | 59 | 90..=97 | 100..=107
    )
}

/// A parameter that is not 38, 48 or 58: small values most of the time, any value now and then.
#[allow(
    clippy::disallowed_types,
    reason = "proptest's prop_oneof! builds a Union"
)]
fn plain_code() -> impl Strategy<Value = u16> {
    prop_oneof![3 => 0u16..=110, 1 => any::<u16>()]
        .prop_filter("not an extended colour", |c| !matches!(*c, 38 | 48 | 58))
}

#[allow(
    clippy::disallowed_types,
    reason = "proptest's prop_oneof! builds a Union"
)]
fn slot() -> impl Strategy<Value = u16> {
    prop_oneof![Just(38u16), Just(48), Just(58)]
}

fn slot_name(slot: u16) -> &'static str {
    match slot {
        38 => "Fg",
        48 => "Bg",
        _ => "UnderlineColour",
    }
}

/// Every list over `alphabet` of length 0 to `max_len`.
fn lists(alphabet: &[u16], max_len: u32) -> impl Iterator<Item = Vec<u16>> + '_ {
    (0..=max_len).flat_map(move |len| {
        let base = alphabet.len();
        let total = base.pow(len);
        (0..total).map(move |mut n| {
            (0..len)
                .map(|_| {
                    let digit = n % base;
                    n /= base;
                    alphabet[digit]
                })
                .collect::<Vec<u16>>()
        })
    })
}

proptest! {
    // Catches: a known code that gives no attribute, an unknown code that does.
    #[test]
    fn each_plain_code_gives_one_attribute_or_none(list in prop::collection::vec(plain_code(), 1..=32)) {
        let want = list.iter().filter(|c| known(**c)).count();
        prop_assert_eq!(texts(&list, 0).len(), want);
    }

    // Catches: state carried from one parameter to the next.
    #[test]
    fn plain_lists_compose(
        a in prop::collection::vec(plain_code(), 1..=16),
        b in prop::collection::vec(plain_code(), 1..=16),
    ) {
        let whole: Vec<u16> = a.iter().chain(&b).copied().collect();
        let mut want = texts(&a, 0);
        want.extend(texts(&b, 0));
        prop_assert_eq!(texts(&whole, 0), want);
    }

    // Catches: a cut colour that skips only its own code (libghostty's reading).
    #[test]
    fn a_cut_extended_colour_ends_the_walk(
        prefix in prop::collection::vec(plain_code(), 1..=8),
        slot in slot(),
        shape in 0u8..5,
        a in any::<u16>(),
        b in any::<u16>(),
    ) {
        let tail: Vec<u16> = match shape {
            0 => vec![slot],
            1 => vec![slot, 5],
            2 => vec![slot, 2],
            3 => vec![slot, 2, a],
            _ => vec![slot, 2, a, b],
        };
        let whole: Vec<u16> = prefix.iter().chain(&tail).copied().collect();
        prop_assert_eq!(texts(&whole, 0), texts(&prefix, 0));
    }

    // Catches: an unknown selector that lets the rest of the list through.
    #[test]
    fn an_unknown_selector_ends_the_walk(
        prefix in prop::collection::vec(plain_code(), 1..=8),
        slot in slot(),
        selector in any::<u16>().prop_filter("not 2 or 5", |s| !matches!(*s, 2 | 5)),
        suffix in prop::collection::vec(any::<u16>(), 0..=8),
    ) {
        let mut whole = prefix.clone();
        whole.extend([slot, selector]);
        whole.extend(&suffix);
        prop_assert_eq!(texts(&whole, 0), texts(&prefix, 0));
    }

    // Catches: any channel arithmetic other than keeping the low byte.
    #[test]
    fn rgb_channels_are_the_low_bytes(slot in slot(), r in any::<u16>(), g in any::<u16>(), b in any::<u16>()) {
        let want = format!(
            "{}(Rgb({}, {}, {}))",
            slot_name(slot),
            r & 0xff,
            g & 0xff,
            b & 0xff
        );
        prop_assert_eq!(texts(&[slot, 2, r, g, b], 0), vec![want]);
    }

    // Catches: a step that does not advance, an attribute count above the list length, a run past the end.
    #[test]
    fn iteration_is_bounded(list in prop::collection::vec(any::<u16>(), 0..=32), colons in any::<u32>()) {
        let mut it = SgrParams::new(&list, SepSet(colons)).iter();
        let got: Vec<_> = it.by_ref().take(list.len() + 2).collect();
        prop_assert!(got.len() <= list.len().max(1));
        prop_assert!(it.next().is_none());
        prop_assert!(it.next().is_none(), "fused");
    }
}

/// Attribute texts of every SGR action the parser produced, the sequence fed in `chunks`.
fn through_parser(chunks: &[&[u8]]) -> Vec<String> {
    #[derive(Default)]
    struct Collect {
        decoder: Decoder,
        seen: Vec<String>,
    }
    impl Sink for Collect {
        fn event(&mut self, event: Event<'_>) -> Flow {
            if let Some(Action::Sgr(p)) = self.decoder.decode(event) {
                self.seen
                    .push(format!("{:?}", p.iter().take(200).collect::<Vec<_>>()));
            }
            Flow::Continue
        }
    }
    let mut parser = Parser::new();
    let mut sink = Collect::default();
    for chunk in chunks {
        parser.feed(chunk, &ValidatedLimits::DEFAULT, &mut sink);
    }
    sink.seen
}

proptest! {
    // Varies the split point and the mix of `;` and `:`; fixes the final byte `m`, the only one that may carry colons.
    // Catches: colon bits lost or shifted when the sequence is cut between feeds.
    #[test]
    fn colons_survive_every_chunk_split(text in "[0-9;:]{0,40}", cut in any::<prop::sample::Index>()) {
        let mut bytes = b"\x1b[".to_vec();
        bytes.extend_from_slice(text.as_bytes());
        bytes.push(b'm');
        let at = cut.index(bytes.len() + 1);
        let (head, tail) = bytes.split_at(at);
        prop_assert_eq!(through_parser(&[&bytes[..]]), through_parser(&[head, tail]));
    }
}

/// Every list of up to five parameters over
/// nine code classes (plain, 2, 4, 5, the three extended slots, unknown, above 255), with every colon mask
/// including a trailing colon, ends within `len` calls and yields at most `max(len, 1)` attributes.
#[test]
fn exhaustive_small_scope_terminates() {
    let alphabet = [0u16, 2, 4, 5, 38, 48, 58, 99, 300];
    let mut checked = 0u64;
    for list in lists(&alphabet, 5) {
        for mask in 0..(1u32 << list.len()) {
            let mut it = SgrParams::new(&list, SepSet(mask)).iter();
            let mut yielded = 0usize;
            for _ in 0..=list.len() {
                if it.next().is_none() {
                    break;
                }
                yielded += 1;
            }
            assert!(it.next().is_none(), "{list:?} {mask:b} did not end");
            assert!(yielded <= list.len().max(1), "{list:?} {mask:b}: {yielded}");
            checked += 1;
        }
    }
    // 1 + 18 + 324 + 5,832 + 104,976 + 1,889,568.
    assert_eq!(checked, 2_000_719, "the sweep shrank");
}
