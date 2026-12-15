//! Registry self-tests: every row is unique, documented, and decodes its own sample to its own action.
#![allow(clippy::arithmetic_side_effects, clippy::indexing_slicing)]

mod decode_support;

use std::collections::BTreeSet;
use tililix_engine::parser::{
    apc_handling, dcs_handling, osc_handling, SeqKind, StrKind, StringHandling, Support, REGISTRY,
};

use decode_support::{is, pending_p4, pending_p5, run};

fn pending(id: &str) -> bool {
    pending_p4::IDS.contains(&id) || pending_p5::IDS.contains(&id)
}

#[test]
fn row_keys_are_unique_and_ids_too() {
    let mut keys = BTreeSet::new();
    let mut ids = BTreeSet::new();
    for def in REGISTRY {
        let key = (
            def.kind,
            def.leader,
            def.intermediates.to_vec(),
            def.final_or_number,
        );
        assert!(keys.insert(key), "duplicate key of {}", def.id);
        assert!(ids.insert(def.id), "duplicate id {}", def.id);
    }
}

#[test]
fn every_row_has_a_doc_line_a_spec_and_a_sample() {
    for def in REGISTRY {
        assert!(def.doc.ends_with('.') && def.doc.len() > 4, "{}", def.id);
        assert!(!def.sample.is_empty(), "{}", def.id);
        assert!(def.arity.0 <= def.arity.1, "{}", def.id);
        let strings = matches!(def.kind, SeqKind::Osc | SeqKind::Dcs | SeqKind::Apc);
        assert_eq!(def.handling.is_some(), strings, "{}", def.id);
    }
}

#[test]
fn registry_rows_decode_their_own_sample() {
    for def in REGISTRY {
        let shown = run(def.sample);
        let streamed = matches!(def.handling, Some(StringHandling::Stream(_)));
        let skipped = matches!(def.handling, Some(StringHandling::Skip));
        if skipped {
            assert!(
                shown.results.is_empty(),
                "{}: a skipped string emits nothing",
                def.id
            );
            continue;
        }
        let first = shown
            .results
            .first()
            .unwrap_or_else(|| panic!("{}: no event", def.id));
        if !streamed {
            assert_eq!(shown.results.len(), 1, "{}: {:?}", def.id, shown.results);
        }
        let stats = shown.decoder.stats();
        match (def.support, &def.expect) {
            (Support::Supported, Some(expect)) if pending(def.id) => {
                assert_eq!(
                    first,
                    &is(Err(tililix_engine::parser::Skip::Unsupported)),
                    "{} is still a stub",
                    def.id
                );
                let _ = expect;
            }
            (Support::Supported, Some(expect)) => {
                assert_eq!(first, &is(Ok(expect.clone())), "{}", def.id);
                assert_eq!(
                    stats.malformed + stats.unknown + stats.unsupported + stats.parsed_ignored,
                    0,
                    "{}",
                    def.id
                );
            }
            (Support::ParsedIgnored(_), None) => {
                assert_eq!(
                    first,
                    &is(Err(tililix_engine::parser::Skip::Ignored)),
                    "{}",
                    def.id
                );
                assert_eq!(stats.parsed_ignored, 1, "{}", def.id);
            }
            other => panic!("{}: inconsistent support and expect {other:?}", def.id),
        }
    }
}

#[test]
fn pending_lists_name_real_supported_rows() {
    for id in pending_p4::IDS.iter().chain(pending_p5::IDS) {
        let def = REGISTRY
            .iter()
            .find(|d| d.id == *id)
            .unwrap_or_else(|| panic!("{id}"));
        assert_eq!(def.support, Support::Supported, "{id}");
    }
}

/// Hand-written framing policy, kept apart from `REGISTRY` so a wrong row cannot hide itself.
/// Numbers follow libghostty's `osc.zig` state machine; 52 and 5522 are its allocating captures,
/// and 1337 streams here because inline images outgrow any buffer.
#[test]
fn string_framing_matches_an_independent_table() {
    use StrKind::*;
    use StringHandling::{Skip, Small, Stream};
    let osc: &[(u16, StringHandling)] = &[
        (0, Small(OscTitle)),
        (1, Small(OscTitle)),
        (2, Small(OscTitle)),
        (4, Small(OscPalette)),
        (5, Small(OscPalette)),
        (104, Small(OscPalette)),
        (105, Small(OscPalette)),
        (7, Small(OscPwd)),
        (8, Small(OscHyperlink)),
        (9, Small(OscNotify)),
        (777, Small(OscNotify)),
        (133, Small(OscPrompt)),
        (52, Stream(Osc52)),
        (1337, Stream(Osc1337)),
        (5522, Stream(Osc5522)),
    ];
    for n in 0..=u16::MAX {
        let want = osc
            .iter()
            .find(|(k, _)| *k == n)
            .map(|(_, h)| *h)
            .unwrap_or(if (10..=19).contains(&n) || (110..=119).contains(&n) {
                Small(OscDynamicColour)
            } else {
                Skip
            });
        assert_eq!(osc_handling(n), want, "OSC {n}");
    }
    for fin in 0..=255u8 {
        for inter in [&b""[..], b"$", b"+", b"!", b"$$", b"$+"] {
            let want = match (inter, fin) {
                (b"$", b'q') => Small(DcsDecrqss),
                (b"+", b'q') => Small(DcsXtgettcap),
                _ => Skip,
            };
            assert_eq!(dcs_handling(inter, fin), want, "DCS {inter:?} {fin}");
        }
        let want = if fin == b'G' { Stream(ApcKitty) } else { Skip };
        assert_eq!(apc_handling(fin), want, "APC {fin}");
    }
}
