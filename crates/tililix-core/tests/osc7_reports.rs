//! OSC 7 / OSC 9;9 bytes → the engine's `Effect::Pwd` → `osc7::parse`.

use proptest::prelude::*;
use std::num::NonZeroU64;
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
use tililix_core::osc7::{parse, PwdReport, MAX_PAYLOAD};
use tililix_engine::effects::{DrainBudget, Effect, Effects};
use tililix_engine::engine::{Engine, HostConfig, HostInfo};
use tililix_engine::parser::ValidatedLimits;
use tililix_engine::storage::Size;

const BEL: u8 = 0x07;
const ESC: u8 = 0x1b;
const CAN: u8 = 0x18;

/// Raw payloads reported while feeding `chunks`, in order, to one engine (one drain per chunk, so a
/// chunk reports at most its last payload).
fn reports(chunks: &[&[u8]]) -> Vec<Vec<u8>> {
    let host = HostConfig::product_seeded(Size { rows: 24, cols: 80 }, NonZeroU64::MIN);
    let mut engine = Engine::new(
        HostInfo::new(host).expect("host values"),
        ValidatedLimits::DEFAULT,
    );
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    let mut out = Vec::new();
    for chunk in chunks {
        engine.feed(chunk, &mut fx);
        out.extend(fx.drain().filter_map(|e| match e {
            Effect::Pwd(raw) => Some(raw),
            _ => None,
        }));
    }
    out
}

/// What the last report in `chunks` means for a shell on `host`.
fn last_report(chunks: &[&[u8]], host: &str) -> Option<PwdReport> {
    reports(chunks).last().and_then(|raw| parse(raw, host))
}

fn set(path: &[u8]) -> Option<PwdReport> {
    Some(PwdReport::Set(PathBuf::from(std::ffi::OsStr::from_bytes(
        path,
    ))))
}

#[test]
fn finds_bel_and_st_terminated_reports() {
    assert_eq!(
        reports(&[b"a\x1b]7;file://h/x\x07b"]),
        vec![b"file://h/x".to_vec()]
    );
    assert_eq!(
        reports(&[b"\x1b]7;file://h/y\x1b\\"]),
        vec![b"file://h/y".to_vec()]
    );
}

#[test]
fn a_report_split_at_every_byte_boundary_is_found() {
    let seq = b"ls\r\n\x1b]7;file://localhost/tmp/a%20b\x1b\\$ ";
    for cut in 0..=seq.len() {
        let (a, b) = seq.split_at(cut);
        assert_eq!(
            reports(&[a, b]),
            vec![b"file://localhost/tmp/a%20b".to_vec()],
            "cut at {cut}"
        );
    }
    let bytes: Vec<&[u8]> = seq.chunks(1).collect();
    assert_eq!(
        reports(&bytes),
        vec![b"file://localhost/tmp/a%20b".to_vec()]
    );
    assert_eq!(last_report(&[seq], "myhost"), set(b"/tmp/a b"));
}

#[test]
fn other_oscs_are_skipped_and_the_last_report_wins() {
    let data = b"\x1b]0;title 7;x\x07\x1b]8;;http://e\x1b\\link\x1b]8;;\x1b\\\
                 \x1b]7;file:///one\x07\x1b]70;nope\x07\x1b]7;file:///two\x07";
    assert_eq!(
        reports(&[data]).last().map(Vec::as_slice),
        Some(&b"file:///two"[..])
    );
    assert!(reports(&[b"plain"]).is_empty());
}

#[test]
fn overlong_and_aborted_reports_are_dropped() {
    let mut long = b"\x1b]7;file:///".to_vec();
    long.extend(std::iter::repeat_n(b'a', MAX_PAYLOAD));
    long.push(BEL);
    // Whatever the engine reports of an overlong payload, parse refuses it.
    assert_eq!(last_report(&[&long], ""), None);
    // The next report still works.
    assert_eq!(
        last_report(&[&long, b"\x1b]7;file:///ok\x07"], ""),
        set(b"/ok")
    );
    assert!(reports(&[b"\x1b]7;file:///x\x18\x07"]).is_empty());
    // A new escape ends the payload; the following report is the last one.
    assert_eq!(
        reports(&[b"\x1b]7;file:///x\x1b]7;file:///y\x07"])
            .last()
            .map(Vec::as_slice),
        Some(&b"file:///y"[..])
    );
}

#[test]
fn controls_inside_the_payload_are_ignored() {
    assert_eq!(
        reports(&[b"\x1b]7;file:///a\x00\r\nb\x07"]),
        vec![b"file:///ab".to_vec()]
    );
}

#[test]
fn remote_and_relative_reports_are_reported_raw_and_rejected_by_parse() {
    assert_eq!(
        last_report(&[b"\x1b]7;file://other/tmp\x07"], "myhost"),
        None
    );
    assert_eq!(
        last_report(&[b"\x1b]7;http://localhost/tmp\x07"], "myhost"),
        None
    );
    assert_eq!(
        last_report(&[b"\x1b]7;file://localhost/a%00b\x07"], "myhost"),
        None
    );
}

#[test]
fn an_empty_report_clears() {
    assert_eq!(
        last_report(&[b"\x1b]7;\x07"], "myhost"),
        Some(PwdReport::Clear)
    );
}

#[test]
fn osc9_9_goes_through_the_same_validation() {
    // ConEmu sends a bare path: not a URL, so it is ignored.
    assert_eq!(reports(&[b"\x1b]9;9;/etc\x07"]), vec![b"/etc".to_vec()]);
    assert_eq!(last_report(&[b"\x1b]9;9;/etc\x07"], "myhost"), None);
    assert_eq!(last_report(&[b"\x1b]9;9;C:\\Users\x07"], "myhost"), None);
    // A file URL is held to the OSC 7 rules: local host only, percent-decoded.
    assert_eq!(
        last_report(&[b"\x1b]9;9;file://localhost/tmp/a%20b\x07"], "myhost"),
        set(b"/tmp/a b")
    );
    assert_eq!(
        last_report(&[b"\x1b]9;9;file://other/tmp\x07"], "myhost"),
        None
    );
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(300))]

    #[test]
    fn arbitrary_bytes_never_panic_or_exceed_the_cap(
        chunks in prop::collection::vec(prop::collection::vec(any::<u8>(), 0..256), 0..16)
    ) {
        let chunks: Vec<&[u8]> = chunks.iter().map(Vec::as_slice).collect();
        for raw in reports(&chunks) {
            prop_assert!(raw.len() <= MAX_PAYLOAD);
            let _ = parse(&raw, "host");
        }
    }

    #[test]
    fn escape_heavy_input_never_panics(
        data in prop::collection::vec(
            prop::sample::select(vec![ESC, b']', b'7', b'9', b';', BEL, b'\\', CAN, b'a', b'/']),
            0..512,
        )
    ) {
        for raw in reports(&[&data]) {
            let _ = parse(&raw, "host");
        }
    }
}
