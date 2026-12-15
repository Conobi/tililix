//! The OSC 52 and OSC 1337 machines on hand-built stream events.

mod clipboard_support;

use clipboard_support::{clear_of, write_of, Machine};
use tililix_engine::clipboard::{ClipboardLocation, ReadPolicy, OSC52_RAW_MAX};
use tililix_engine::parser::{Flow, StreamEvent, StreamKind, Terminator};

use ClipboardLocation::{Primary, Selection, Standard};

#[test]
fn an_osc52_write_is_applied_at_end_only() {
    let mut m = Machine::new(true, ReadPolicy::Deny);
    m.event(StreamEvent::Begin(StreamKind::Osc52));
    m.event(StreamEvent::Data(b"c;aGVsbG8="));
    assert!(m.host.writes.is_empty(), "nothing before End");
    m.event(StreamEvent::End(Terminator::Bel));
    assert_eq!(m.take_writes(), [write_of(Standard, "hello")]);
    assert!(m.host.replies.is_empty() && m.host.reads.is_empty());
}

#[test]
fn the_terminator_is_irrelevant_to_a_write() {
    for terminator in [Terminator::Bel, Terminator::St] {
        let mut m = Machine::new(true, ReadPolicy::Deny);
        assert!(!m.send(StreamKind::Osc52, b"c;aGVsbG8=", terminator));
        assert_eq!(m.take_writes(), [write_of(Standard, "hello")]);
        assert!(m.host.replies.is_empty());
    }
}

#[test]
fn the_first_header_byte_decides_the_location() {
    for (header, want) in [
        ("c", Standard),
        ("s", Selection),
        ("p", Primary),
        ("cp", Standard),
        ("pc", Primary),
        ("sx", Selection),
        ("", Standard),
        ("x", Standard),
        ("C", Standard),
        ("0", Standard),
    ] {
        let mut m = Machine::new(true, ReadPolicy::Deny);
        assert!(!m.osc52(&format!("{header};aGk=")), "{header:?}");
        assert_eq!(m.take_writes(), [write_of(want, "hi")], "{header:?}");
    }
}

#[test]
fn a_header_over_16_bytes_is_skipped_and_16_is_not() {
    let mut m = Machine::new(true, ReadPolicy::Deny);
    m.event(StreamEvent::Begin(StreamKind::Osc52));
    assert_eq!(
        m.event(StreamEvent::Data(b"ccccccccccccccccc")),
        Flow::AbortStream,
        "the 17th header byte skips the string"
    );
    assert!(m.host.writes.is_empty());

    let mut m = Machine::new(true, ReadPolicy::Deny);
    assert!(m.osc52(&format!("{};aGk=", "c".repeat(17))));
    assert!(m.host.writes.is_empty());

    let mut m = Machine::new(true, ReadPolicy::Deny);
    assert!(!m.osc52(&format!("{};aGk=", "c".repeat(16))));
    assert_eq!(m.take_writes(), [write_of(Standard, "hi")]);
}

#[test]
fn a_string_without_a_header_separator_does_nothing() {
    let mut m = Machine::new(true, ReadPolicy::Ask);
    assert!(!m.osc52("c"));
    assert!(m.host.writes.is_empty() && m.host.reads.is_empty() && m.host.replies.is_empty());
}

#[test]
fn a_read_is_exactly_a_question_mark() {
    for (data, location) in [
        (";?", Standard),
        ("c;?", Standard),
        ("s;?", Selection),
        ("p;?", Primary),
    ] {
        for (policy, allowed) in [(ReadPolicy::Deny, false), (ReadPolicy::Ask, true)] {
            let mut m = Machine::new(false, policy);
            assert!(!m.osc52(data), "{data:?}");
            assert_eq!(
                m.host.reads,
                [(location, Terminator::Bel, allowed)],
                "{data:?} {policy:?}"
            );
            assert!(m.host.writes.is_empty());
        }
    }
    for data in ["c;?x", "c;??", "c;x?", "c;?=", "c;? "] {
        let mut m = Machine::new(true, ReadPolicy::Ask);
        let _ = m.osc52(data);
        assert!(m.host.reads.is_empty(), "{data:?}");
        assert!(m.host.writes.is_empty(), "{data:?}");
        assert!(m.host.replies.is_empty(), "{data:?}");
    }
}

#[test]
fn a_read_echoes_the_requests_terminator() {
    let mut m = Machine::new(false, ReadPolicy::Ask);
    m.send(StreamKind::Osc52, b"c;?", Terminator::St);
    assert_eq!(m.host.reads, [(Standard, Terminator::St, true)]);
}

#[test]
fn a_denied_write_is_skipped_at_its_first_payload_byte() {
    let mut m = Machine::new(false, ReadPolicy::Ask);
    m.event(StreamEvent::Begin(StreamKind::Osc52));
    assert_eq!(m.event(StreamEvent::Data(b"c")), Flow::Continue);
    assert_eq!(m.event(StreamEvent::Data(b";")), Flow::Continue);
    assert_eq!(m.event(StreamEvent::Data(b"a")), Flow::AbortStream);
    assert!(m.host.writes.is_empty() && m.host.replies.is_empty() && m.host.reads.is_empty());
}

#[test]
fn an_empty_payload_clears_only_when_writes_are_allowed() {
    let mut m = Machine::new(true, ReadPolicy::Deny);
    assert!(!m.osc52("c;"));
    assert!(!m.osc52("s;"));
    assert_eq!(m.take_writes(), [clear_of(Standard), clear_of(Selection)]);
    let mut m = Machine::new(false, ReadPolicy::Deny);
    assert!(!m.osc52("c;"));
    assert!(m.host.writes.is_empty());
}

#[test]
fn invalid_base64_and_invalid_utf8_do_nothing() {
    for data in ["c;@@@@", "c;aGk=x", "c;aG k=", "c;aGk=="] {
        let mut m = Machine::new(true, ReadPolicy::Deny);
        assert!(m.osc52(data), "{data:?} aborts at the bad byte");
        assert!(
            m.host.writes.is_empty() && m.host.replies.is_empty(),
            "{data:?}"
        );
    }
    for data in ["c;a", "c;//4=", "c;wA=="] {
        let mut m = Machine::new(true, ReadPolicy::Deny);
        assert!(!m.osc52(data), "{data:?} ends normally");
        assert!(
            m.host.writes.is_empty() && m.host.replies.is_empty(),
            "{data:?}"
        );
    }
}

#[test]
fn text_is_kept_byte_for_byte() {
    let text = "a\u{202E}b\u{200B}c\u{FEFF}\u{2066}\u{7}\u{1b}\u{0}d é 日本";
    let mut m = Machine::new(true, ReadPolicy::Deny);
    assert!(!m.osc52(&format!("c;{}", clipboard_support::b64(text.as_bytes()))));
    assert_eq!(m.take_writes(), [write_of(Standard, text)]);
}

#[test]
fn a_write_over_the_raw_cap_is_skipped() {
    let groups = OSC52_RAW_MAX / 3;
    let mut m = Machine::new(true, ReadPolicy::Deny);
    m.step = 1 << 20;
    assert!(
        !m.osc52(&format!("c;{}", "QUFB".repeat(groups))),
        "exactly the cap"
    );
    let written = m.take_writes();
    assert_eq!(written.len(), 1);
    assert_eq!(
        written[0].text.as_ref().map(String::len),
        Some(OSC52_RAW_MAX)
    );

    let mut m = Machine::new(true, ReadPolicy::Deny);
    m.step = 1 << 20;
    assert!(
        m.osc52(&format!("c;{}", "QUFB".repeat(groups + 1))),
        "three bytes over"
    );
    assert!(m.host.writes.is_empty());
}

#[test]
fn the_same_bytes_in_any_slicing_give_the_same_result() {
    let cases: [(StreamKind, &[u8]); 12] = [
        (StreamKind::Osc52, b"c;aGVsbG8="),
        (StreamKind::Osc52, b"s;Y2Fmw6k="),
        (StreamKind::Osc52, b"c;"),
        (StreamKind::Osc52, b";?"),
        (StreamKind::Osc52, b"p;?"),
        (StreamKind::Osc52, b"c;?x"),
        (StreamKind::Osc52, b"c;@@@@"),
        (StreamKind::Osc52, b"ccccccccccccccccc;aGk="),
        (StreamKind::Osc52, b"cc"),
        (StreamKind::Osc1337, b"Copy=:aGVsbG8="),
        (StreamKind::Osc1337, b"File=x"),
        (StreamKind::Osc1337, b"Copy=:"),
    ];
    for (kind, data) in cases {
        let run = |step: usize| {
            let mut m = Machine::new(true, ReadPolicy::Ask);
            m.step = step;
            let aborted = m.send(kind, data, Terminator::St);
            (aborted, m.host.writes, m.host.replies, m.host.reads)
        };
        let whole = run(usize::MAX);
        for step in [1, 2, 3, 5, 7, 4096] {
            assert_eq!(run(step), whole, "{kind:?} {data:?} step {step}");
        }
    }
}

#[test]
fn begin_resets_an_unfinished_stream_and_abort_drops_it() {
    let mut m = Machine::new(true, ReadPolicy::Deny);
    m.event(StreamEvent::Begin(StreamKind::Osc52));
    m.event(StreamEvent::Data(b"c;aGVs"));
    assert!(!m.osc52("c;aGk="));
    assert_eq!(
        m.take_writes(),
        [write_of(Standard, "hi")],
        "the cut string left nothing behind"
    );

    m.cancelled(StreamKind::Osc52, b"c;aGVsbG8=");
    assert!(m.host.writes.is_empty(), "an aborted string has no effect");
    assert!(!m.osc52("c;aGk="));
    assert_eq!(m.take_writes(), [write_of(Standard, "hi")]);
}

#[test]
fn an_apc_stream_and_stray_events_are_ignored() {
    let mut m = Machine::new(true, ReadPolicy::Ask);
    assert!(!m.send(StreamKind::ApcKitty, b"Gi=1;AAAA", Terminator::St));
    assert_eq!(m.event(StreamEvent::Data(b"c;aGk=")), Flow::Continue);
    assert_eq!(m.event(StreamEvent::End(Terminator::Bel)), Flow::Continue);
    assert!(m.host.writes.is_empty() && m.host.replies.is_empty() && m.host.reads.is_empty());
}

#[test]
fn reset_drops_an_open_stream() {
    let mut m = Machine::new(true, ReadPolicy::Deny);
    m.event(StreamEvent::Begin(StreamKind::Osc52));
    m.event(StreamEvent::Data(b"c;aGk="));
    m.streams.reset();
    m.event(StreamEvent::End(Terminator::Bel));
    assert!(m.host.writes.is_empty());
}

#[test]
fn osc1337_copy_is_a_standard_write() {
    let mut m = Machine::new(true, ReadPolicy::Deny);
    assert!(!m.osc1337("Copy=:aGVsbG8="));
    assert_eq!(m.take_writes(), [write_of(Standard, "hello")]);
    assert!(!m.osc1337("Copy=:"));
    assert_eq!(
        m.take_writes(),
        [clear_of(Standard)],
        "no payload clears, as OSC 52 does"
    );
}

#[test]
fn another_1337_subcommand_is_skipped_at_the_first_wrong_byte() {
    let mut m = Machine::new(true, ReadPolicy::Deny);
    m.event(StreamEvent::Begin(StreamKind::Osc1337));
    assert_eq!(
        m.event(StreamEvent::Data(b"File=name=a;size=1:AAAA")),
        Flow::AbortStream
    );
    m.event(StreamEvent::Begin(StreamKind::Osc1337));
    assert_eq!(m.event(StreamEvent::Data(b"Cop")), Flow::Continue);
    assert_eq!(m.event(StreamEvent::Data(b"y=x")), Flow::AbortStream);
    m.event(StreamEvent::Begin(StreamKind::Osc1337));
    m.event(StreamEvent::Data(b"Cop"));
    m.event(StreamEvent::End(Terminator::Bel));
    assert!(m.host.writes.is_empty(), "a cut prefix is no write");
}

#[test]
fn a_denied_1337_copy_is_skipped_at_its_first_payload_byte() {
    let mut m = Machine::new(false, ReadPolicy::Deny);
    m.event(StreamEvent::Begin(StreamKind::Osc1337));
    assert_eq!(m.event(StreamEvent::Data(b"Copy=:")), Flow::Continue);
    assert_eq!(m.event(StreamEvent::Data(b"a")), Flow::AbortStream);
    let mut m = Machine::new(false, ReadPolicy::Deny);
    assert!(!m.osc1337("Copy=:"), "an empty copy is not a write to skip");
    assert!(m.host.writes.is_empty());
    let mut m = Machine::new(true, ReadPolicy::Deny);
    assert!(m.osc1337("Copy=:?"), "1337 has no read: '?' is bad base64");
    assert!(m.host.writes.is_empty() && m.host.reads.is_empty());
}

#[test]
fn an_osc52_write_refused_at_end_writes_nothing() {
    let mut m = Machine::new(true, ReadPolicy::Deny);
    m.event(StreamEvent::Begin(StreamKind::Osc52));
    assert_eq!(m.event(StreamEvent::Data(b"c;aGVs")), Flow::Continue);
    m.policy.write = false;
    m.event(StreamEvent::Data(b"bG8="));
    m.event(StreamEvent::End(Terminator::Bel));
    assert!(m.host.writes.is_empty(), "{:?}", m.host.writes);
}

#[test]
fn an_osc1337_write_refused_at_end_writes_nothing() {
    let mut m = Machine::new(true, ReadPolicy::Deny);
    m.event(StreamEvent::Begin(StreamKind::Osc1337));
    assert_eq!(m.event(StreamEvent::Data(b"Copy=:aGVs")), Flow::Continue);
    m.policy.write = false;
    m.event(StreamEvent::Data(b"bG8="));
    m.event(StreamEvent::End(Terminator::Bel));
    assert!(m.host.writes.is_empty(), "{:?}", m.host.writes);
}
