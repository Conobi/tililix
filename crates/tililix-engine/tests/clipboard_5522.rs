//! The OSC 5522 machine on hand-built stream events.

mod clipboard_support;

use clipboard_support::{b64, clear_of, write_of, Machine};
use tililix_engine::clipboard::{ClipboardLocation, ReadPolicy};
use tililix_engine::parser::{StreamKind, Terminator};

use ClipboardLocation::{Primary, Standard};

const EPERM_READ: &str = "\x1b]5522;type=read:status=EPERM\x1b\\";

fn machine() -> Machine {
    Machine::new(true, ReadPolicy::Deny)
}

#[test]
fn a_read_is_told_eperm_with_its_id_and_location() {
    let mut m = machine();
    assert!(!m.k5522("type=read:id=r1:loc=primary", None));
    assert_eq!(
        m.take_replies(),
        ["\x1b]5522;type=read:status=EPERM:loc=primary:id=r1\x1b\\"]
    );
    assert!(
        m.host.writes.is_empty() && m.host.reads.is_empty(),
        "no effect, no request"
    );
    assert!(!m.k5522("type=read", Some("anything after the metadata")));
    assert_eq!(
        m.take_replies(),
        [EPERM_READ],
        "a payload is consumed, not an error"
    );
}

#[test]
fn the_reply_echoes_the_requests_terminator() {
    let mut m = machine();
    m.send(StreamKind::Osc5522, b"type=read", Terminator::Bel);
    assert_eq!(m.take_replies(), ["\x1b]5522;type=read:status=EPERM\x07"]);
}

#[test]
fn a_denied_write_is_told_eperm_at_its_end() {
    let mut m = Machine::new(false, ReadPolicy::Deny);
    assert!(!m.k5522("type=write:id=w", Some("not looked at")));
    assert_eq!(
        m.take_replies(),
        ["\x1b]5522;type=write:status=EPERM:id=w\x1b\\"]
    );
    assert!(m.host.writes.is_empty());
}

#[test]
fn oversized_metadata_is_skipped_and_exactly_2048_bytes_is_not() {
    let pad = |total: usize| format!("type=read:x={}", "a".repeat(total - "type=read:x=".len()));
    let mut m = machine();
    assert!(!m.k5522(&pad(2_048), Some("p")));
    assert_eq!(m.take_replies(), [EPERM_READ]);
    let mut m = machine();
    assert!(
        m.k5522(&pad(2_049), Some("p")),
        "the 2049th byte skips the packet"
    );
    assert!(m.take_replies().is_empty());
    let mut m = machine();
    assert!(m.k5522(&pad(100_000), None));
    assert!(m.take_replies().is_empty());
}

#[test]
fn malformed_or_unknown_packets_are_dropped_without_a_reply() {
    for meta in [
        "",
        "type=read:bare",
        "type=bobr",
        "loc=primary",
        "type=write:type=bobr",
        "type=",
    ] {
        for payload in [None, Some("x")] {
            let mut m = machine();
            let _ = m.k5522(meta, payload);
            assert!(m.take_replies().is_empty(), "{meta:?} {payload:?}");
            assert!(m.host.writes.is_empty(), "{meta:?} {payload:?}");
        }
    }
    let mut m = machine();
    assert!(
        !m.k5522("type=bobr:type=read", None),
        "the last duplicate wins"
    );
    assert_eq!(m.take_replies(), [EPERM_READ]);
}

#[test]
fn osc5522_overlong_or_odd_id_is_refused_not_truncated() {
    for bad in ["a b", "a/b", "é", "a\u{1}b"] {
        let mut m = machine();
        assert!(!m.k5522(&format!("type=write:id={bad}"), None), "{bad:?}");
        assert_eq!(
            m.take_replies(),
            ["\x1b]5522;type=write:status=EINVAL\x1b\\"],
            "{bad:?}"
        );
    }
    let mut m = machine();
    m.k5522(&format!("type=write:id={}", "x".repeat(257)), None);
    assert_eq!(
        m.take_replies(),
        ["\x1b]5522;type=write:status=EINVAL\x1b\\"]
    );
    let long = "x".repeat(256);
    let mut m = machine();
    m.k5522(&format!("type=write:id={long}"), None);
    m.k5522("type=wdata", None);
    assert_eq!(
        m.take_replies(),
        [format!("\x1b]5522;type=write:status=DONE:id={long}\x1b\\")],
        "256 bytes is kept whole"
    );
}

#[test]
fn a_read_with_a_refused_id_is_ignored_and_keeps_the_transaction() {
    let mut m = machine();
    m.k5522("type=write:id=ok", None);
    m.k5522("type=read:id=a b", None);
    assert!(
        m.take_replies().is_empty(),
        "no type=write answer to a read"
    );
    m.k5522("type=wdata", None);
    assert_eq!(
        m.take_replies(),
        ["\x1b]5522;type=write:status=DONE:id=ok\x1b\\"],
        "the open write was not dropped"
    );
}

#[test]
fn a_refused_id_drops_the_open_transaction() {
    let mut m = machine();
    m.k5522("type=write:id=ok", None);
    m.k5522("type=write:id=a b", None);
    m.take_replies();
    m.k5522("type=wdata", None);
    assert!(m.take_replies().is_empty(), "nothing left to commit");
    assert!(m.host.writes.is_empty());
}

#[test]
fn wdata_without_a_transaction_is_ignored() {
    let mut m = machine();
    let mime = b64(b"text/plain");
    assert!(
        m.k5522(&format!("type=wdata:mime={mime}"), Some("aGk=")),
        "skipped at the `;`"
    );
    assert!(m.k5522(&format!("type=walias:mime={mime}"), Some("YQ==")));
    assert!(
        !m.k5522("type=wdata", None),
        "a commit with no transaction does nothing"
    );
    assert!(!m.k5522("type=wdata:mime=@@@@", None));
    assert!(m.take_replies().is_empty() && m.host.writes.is_empty());
}

#[test]
fn an_empty_transaction_commits_as_a_clear_with_its_id_and_location() {
    let mut m = machine();
    m.k5522("type=write:id=c1", None);
    m.k5522("type=wdata", None);
    assert_eq!(m.take_writes(), [clear_of(Standard)]);
    assert_eq!(
        m.take_replies(),
        ["\x1b]5522;type=write:status=DONE:id=c1\x1b\\"]
    );
    m.k5522("type=write:loc=primary", None);
    m.k5522("type=wdata:id=ignored", Some("ignored payload"));
    assert_eq!(m.take_writes(), [clear_of(Primary)]);
    assert_eq!(
        m.take_replies(),
        ["\x1b]5522;type=write:status=DONE:loc=primary\x1b\\"]
    );
}

#[test]
fn a_second_write_replaces_the_first_and_a_read_leaves_it_alone() {
    let mut m = machine();
    m.k5522("type=write:id=a", None);
    m.k5522("type=write:id=b:loc=primary", None);
    m.k5522("type=read:id=r", None);
    m.take_replies();
    m.k5522("type=wdata", None);
    assert_eq!(
        m.take_replies(),
        ["\x1b]5522;type=write:status=DONE:loc=primary:id=b\x1b\\"]
    );
    assert_eq!(m.take_writes(), [clear_of(Primary)]);
    m.k5522("type=wdata", None);
    assert!(m.take_replies().is_empty(), "the transaction is spent");
}

#[test]
fn a_commit_after_writes_are_turned_off_is_eperm() {
    let mut m = machine();
    m.k5522("type=write:id=p", None);
    m.policy.write = false;
    m.k5522("type=wdata", None);
    assert_eq!(
        m.take_replies(),
        ["\x1b]5522;type=write:status=EPERM:id=p\x1b\\"]
    );
    assert!(m.host.writes.is_empty());
}

#[test]
fn a_cut_packet_changes_nothing_and_the_transaction_survives() {
    let mut m = machine();
    m.k5522("type=write:id=a", None);
    m.cancelled(StreamKind::Osc5522, b"type=write:id=b");
    m.k5522("type=wdata", None);
    assert_eq!(
        m.take_replies(),
        ["\x1b]5522;type=write:status=DONE:id=a\x1b\\"]
    );
}

const PLAIN: &str = "text/plain";
const EINVAL: &str = "\x1b]5522;type=write:status=EINVAL:id=t\x1b\\";
const DONE: &str = "\x1b]5522;type=write:status=DONE:id=t\x1b\\";

/// A machine with an open transaction `id=t`.
fn open() -> Machine {
    let mut m = machine();
    m.k5522("type=write:id=t", None);
    m
}

fn data(m: &mut Machine, mime: &str, payload: &str) -> bool {
    m.k5522(
        &format!("type=wdata:mime={}", b64(mime.as_bytes())),
        Some(payload),
    )
}

#[test]
fn a_transaction_commits_its_text_with_its_id() {
    let mut m = open();
    assert!(!data(&mut m, PLAIN, &b64("héllo 日本".as_bytes())));
    assert!(m.take_replies().is_empty(), "a data packet is not answered");
    m.k5522("type=wdata", None);
    assert_eq!(m.take_writes(), [write_of(Standard, "héllo 日本")]);
    assert_eq!(m.take_replies(), [DONE]);
}

#[test]
fn chunks_of_one_mime_are_one_stream_split_anywhere() {
    for step in [1, 2, 3, 4, 5, 7] {
        let mut m = open();
        for chunk in "aGVsbG8gd29ybGQ=".as_bytes().chunks(step) {
            assert!(
                !data(&mut m, PLAIN, std::str::from_utf8(chunk).expect("ascii")),
                "{step}"
            );
        }
        m.k5522("type=wdata", None);
        assert_eq!(
            m.take_writes(),
            [write_of(Standard, "hello world")],
            "step {step}"
        );
    }
}

#[test]
fn a_packet_ending_in_padding_restarts_the_base64_stream() {
    let mut m = open();
    data(&mut m, PLAIN, "aGk=");
    data(&mut m, PLAIN, "IHRoZXJl");
    data(&mut m, PLAIN, "IQ==");
    data(&mut m, PLAIN, "Zm9v");
    m.k5522("type=wdata", None);
    assert_eq!(m.take_writes(), [write_of(Standard, "hi there!foo")]);
}

#[test]
fn the_machine_is_slicing_independent() {
    let reference = {
        let mut m = open();
        data(&mut m, PLAIN, "aGVsbG8=");
        m.k5522("type=wdata", None);
        (m.take_writes(), m.take_replies())
    };
    for step in [1, 2, 3, 5, 4096] {
        let mut m = open();
        m.step = step;
        data(&mut m, PLAIN, "aGVsbG8=");
        m.k5522("type=wdata", None);
        assert_eq!(
            (m.take_writes(), m.take_replies()),
            reference,
            "step {step}"
        );
    }
}

#[test]
fn the_first_text_entry_wins_whatever_its_name() {
    for (first, second, want) in [
        ("text/html", "UTF8_STRING", "second"),
        ("text/html", "text/plain;charset=utf-8", "second"),
        ("TEXT", "STRING", "first"),
        ("text/plain", "text/html", "first"),
        ("image/png", "STRING", "second"),
    ] {
        let mut m = open();
        data(&mut m, first, &b64(b"first"));
        data(&mut m, second, &b64(b"second"));
        m.k5522("type=wdata", None);
        assert_eq!(
            m.take_writes(),
            [write_of(Standard, want)],
            "{first} then {second}"
        );
    }
}

#[test]
fn a_transaction_with_no_text_mime_is_einval() {
    let mut m = open();
    data(&mut m, "text/html", &b64(b"<b>hi</b>"));
    m.k5522("type=wdata", None);
    assert_eq!(m.take_replies(), [EINVAL]);
    assert!(m.host.writes.is_empty());
    assert!(!m.streams.has_transaction());
}

#[test]
fn a_mime_can_be_left_and_returned_to_and_the_later_data_wins() {
    let mut m = open();
    data(&mut m, "text/html", &b64(b"<i>x</i>"));
    data(&mut m, PLAIN, &b64(b"old"));
    data(&mut m, "text/html", &b64(b"<b>y</b>"));
    data(&mut m, PLAIN, &b64(b"new"));
    m.k5522("type=wdata", None);
    assert_eq!(m.take_writes(), [write_of(Standard, "new")]);
    assert_eq!(m.take_replies(), [DONE]);
}

#[test]
fn a_text_mime_that_is_not_utf8_is_einval_with_no_event() {
    let mut m = open();
    data(&mut m, PLAIN, "//4=");
    m.k5522("type=wdata", None);
    assert!(m.host.writes.is_empty());
    assert_eq!(m.take_replies(), [EINVAL]);
}

#[test]
fn bad_base64_fails_the_transaction_at_its_end() {
    for payload in ["@@@@", "aG k=", "aGk=x", "a"] {
        let mut m = open();
        let aborted = data(&mut m, PLAIN, payload);
        assert!(
            !aborted,
            "{payload:?} keeps consuming: the reply needs the terminator"
        );
        let replies = m.take_replies();
        if payload == "a" {
            assert!(
                replies.is_empty(),
                "an open tail is only wrong when the region closes"
            );
            m.k5522("type=wdata", None);
            assert_eq!(m.take_replies(), [EINVAL], "{payload:?} at commit");
        } else {
            assert_eq!(replies, [EINVAL], "{payload:?}");
        }
        assert!(!m.streams.has_transaction(), "{payload:?}");
        assert!(m.host.writes.is_empty());
    }
}

#[test]
fn an_unpadded_tail_is_einval_when_the_mime_switches() {
    let mut m = open();
    data(&mut m, PLAIN, "aGk");
    data(&mut m, "text/html", "PGI+");
    assert_eq!(m.take_replies(), [EINVAL]);
    assert!(!m.streams.has_transaction());
}

#[test]
fn a_cut_data_packet_leaves_no_bytes_behind() {
    let mut m = open();
    data(&mut m, PLAIN, "aGVsbG8=");
    let mime = b64(PLAIN.as_bytes());
    m.cancelled(
        StreamKind::Osc5522,
        format!("type=wdata:mime={mime};IHdvcmxk").as_bytes(),
    );
    assert!(
        m.streams.has_transaction(),
        "a cut packet does not end the transaction"
    );
    m.k5522("type=wdata", None);
    assert_eq!(m.take_writes(), [write_of(Standard, "hello")]);

    let mut m = open();
    data(&mut m, PLAIN, "aGVs");
    m.cancelled(
        StreamKind::Osc5522,
        format!("type=wdata:mime={mime};bG8").as_bytes(),
    );
    data(&mut m, PLAIN, "bG8=");
    m.k5522("type=wdata", None);
    assert_eq!(
        m.take_writes(),
        [write_of(Standard, "hello")],
        "the decoder rolled back too"
    );

    // Whole groups decoded before the cut must leave the spool, not only the region's range.
    let mut m = open();
    data(&mut m, PLAIN, "aGVs");
    m.cancelled(
        StreamKind::Osc5522,
        format!("type=wdata:mime={mime};bG8hbG8hbG8h").as_bytes(),
    );
    data(&mut m, PLAIN, "bG8=");
    m.k5522("type=wdata", None);
    assert_eq!(
        m.take_writes(),
        [write_of(Standard, "hello")],
        "a cut group is taken back"
    );
}

#[test]
fn a_data_packet_with_a_bad_mime_fails_the_transaction() {
    let mut m = open();
    m.k5522("type=wdata:mime=@@@@", Some("aGk="));
    assert_eq!(m.take_replies(), [EINVAL]);
    assert!(!m.streams.has_transaction());
    let mut m = open();
    m.k5522(
        &format!("type=wdata:mime={}", b64("a".repeat(256).as_bytes())),
        Some("aGk="),
    );
    assert_eq!(
        m.take_replies(),
        ["\x1b]5522;type=write:status=EFBIG:id=t\x1b\\"]
    );
}

#[test]
fn held_bytes_follow_the_transaction() {
    let mut m = open();
    assert_eq!(m.streams.held_bytes(), 0);
    data(&mut m, PLAIN, &"QUFB".repeat(1_000));
    assert!(m.streams.held_bytes() >= 3_000);
    m.streams.reset();
    assert_eq!(m.streams.held_bytes(), 0);
    assert!(!m.streams.has_transaction());
}
