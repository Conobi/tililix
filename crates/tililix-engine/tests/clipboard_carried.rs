//! The libghostty wrapper's clipboard tests, carried onto the engine: the real parser, the real
//! streams and the real queue-backed host. Expected bytes are unchanged; the only difference
//! is that an answer to a refused read waits its turn in the reply queue.

mod clipboard_support;

use clipboard_support::{b64, clear_of, kitty_write, osc52, write_of, Rig};
use tililix_engine::clipboard::{ClipboardLocation, ClipboardPolicy, ReadPolicy};
use tililix_engine::effects::{
    reply_bytes, ClipboardContents, Da1, Reply, Request, Resolution, DEFAULT_MAX_READS,
};
use tililix_engine::parser::{Event, Flow, Parser, Sink, StreamEvent, Terminator, ValidatedLimits};

use ClipboardLocation::{Primary, Selection, Standard};

const DONE: &[u8] = b"\x1b]5522;type=write:status=DONE\x1b\\";

#[test]
fn osc52_and_osc1337_writes_reach_the_effect() {
    let mut rig = Rig::new(true, ReadPolicy::Deny);
    rig.feed(b"\x1b]52;c;aGVsbG8=\x07");
    assert_eq!(rig.take().writes, [write_of(Standard, "hello")]);
    rig.feed(b"\x1b]1337;Copy=:Zm9v\x1b\\");
    assert_eq!(rig.take().writes, [write_of(Standard, "foo")]);
    assert!(rig.flushed().is_empty(), "a write is not answered");
}

#[test]
fn selection_and_primary_writes_share_the_primary_target() {
    assert_eq!(Selection.target(), Primary.target());
    assert_ne!(Standard.target(), Primary.target());
    let mut rig = Rig::new(true, ReadPolicy::Deny);
    rig.feed(b"\x1b]52;s;YQ==\x07\x1b]52;p;Yg==\x07");
    assert_eq!(
        rig.take().writes,
        [write_of(Selection, "a"), write_of(Primary, "b")],
        "each location keeps its own slot; the host maps both to the primary selection"
    );
}

#[test]
fn an_empty_osc52_payload_is_a_clear() {
    let mut rig = Rig::new(true, ReadPolicy::Deny);
    rig.feed(b"\x1b]52;c;\x07\x1b]52;p;\x1b\\");
    assert_eq!(rig.take().writes, [clear_of(Standard), clear_of(Primary)]);
}

#[test]
fn an_osc5522_write_with_charset_text_is_done() {
    let mut rig = Rig::new(true, ReadPolicy::Deny);
    rig.feed(&kitty_write("text/plain;charset=utf-8", b"Ghost"));
    assert_eq!(rig.take().writes, [write_of(Standard, "Ghost")]);
    assert_eq!(rig.flushed(), DONE);
}

#[test]
fn a_write_without_utf8_text_raises_no_event() {
    let mut rig = Rig::new(true, ReadPolicy::Deny);
    for (mime, data) in [
        ("text/html", &b"<b>hi</b>"[..]),
        ("text/plain", &[0xff, 0xfe][..]),
    ] {
        rig.feed(&kitty_write(mime, data));
        assert!(rig.take().writes.is_empty(), "{mime}");
        assert_eq!(
            rig.flushed(),
            b"\x1b]5522;type=write:status=EINVAL\x1b\\",
            "{mime}"
        );
    }
    rig.feed(b"\x1b]52;c;//4=\x07");
    assert!(rig.take().writes.is_empty());
    assert!(rig.flushed().is_empty(), "an OSC 52 write has no reply");
}

#[test]
fn denied_writes_raise_no_event_and_osc5522_is_told_eperm() {
    let mut rig = Rig::new(false, ReadPolicy::Deny);
    rig.feed(b"\x1b]52;c;aGVsbG8=\x07\x1b]1337;Copy=:aGk=\x07");
    assert!(rig.take().writes.is_empty());
    assert!(rig.flushed().is_empty());
    rig.feed(&kitty_write("text/plain", b"Ghost"));
    assert!(rig.take().writes.is_empty());
    assert_eq!(
        rig.flushed(),
        b"\x1b]5522;type=write:status=EPERM\x1b\\",
        "one reply for the write; the data and commit packets that follow are ignored"
    );
}

#[test]
fn da1_advertises_the_clipboard_only_while_writes_are_allowed() {
    let da1 = |policy: ClipboardPolicy| {
        let mut codes = vec![1, 6, 22];
        if policy.advertises_osc52() {
            codes.push(52);
        }
        reply_bytes(&Reply::Da1(Da1::new(62, &codes)))
    };
    let allowed = ClipboardPolicy {
        write: true,
        read: ReadPolicy::Deny,
    };
    assert_eq!(da1(allowed), b"\x1b[?62;1;6;22;52c");
    assert_eq!(
        da1(ClipboardPolicy {
            write: false,
            ..allowed
        }),
        b"\x1b[?62;1;6;22c"
    );
    assert!(
        !ClipboardPolicy::default().advertises_osc52(),
        "denied by default"
    );
}

#[test]
fn an_unanswered_read_cancelled_gets_exactly_an_empty_answer() {
    for (request, answer) in [
        (&b"\x1b]52;c;?\x07"[..], &b"\x1b]52;c;\x07"[..]),
        (b"\x1b]52;c;?\x1b\\", b"\x1b]52;c;\x1b\\"),
        (b"\x1b]52;p;?\x07", b"\x1b]52;p;\x07"),
        (b"\x1b]52;s;?\x07", b"\x1b]52;s;\x07"),
    ] {
        for policy in [ReadPolicy::Ask, ReadPolicy::Deny] {
            let mut rig = Rig::new(true, policy);
            rig.feed(request);
            let drained = rig.take();
            if policy == ReadPolicy::Ask {
                assert_eq!(drained.requests.len(), 1, "{request:?}");
                assert!(rig.flushed().is_empty(), "held until the host answers");
                rig.answer(drained.requests[0].0, Resolution::Empty);
            } else {
                assert!(drained.requests.is_empty(), "{request:?}");
            }
            assert_eq!(rig.flushed(), answer, "{request:?} {policy:?}");
            assert!(drained.writes.is_empty());
        }
    }
}

#[test]
fn a_read_is_a_request_and_its_slot_is_held_in_order() {
    let mut rig = Rig::new(false, ReadPolicy::Ask);
    rig.feed(b"\x1b]52;c;?\x07");
    rig.queue
        .push_reply(Reply::Da2 { firmware: 0 })
        .expect("room");
    rig.feed(b"\x1b]52;s;?\x1b\\");
    let drained = rig.take();
    assert!(matches!(
        drained.requests.as_slice(),
        [
            (
                _,
                Request::ClipboardRead {
                    location: Standard,
                    terminator: Terminator::Bel
                }
            ),
            (
                _,
                Request::ClipboardRead {
                    location: Selection,
                    terminator: Terminator::St
                }
            ),
        ]
    ));
    assert!(
        rig.flushed().is_empty(),
        "the reply behind the first read waits for it"
    );
    rig.answer(
        drained.requests[0].0,
        Resolution::Clipboard(Some(ClipboardContents::new(b"hi".to_vec()))),
    );
    assert_eq!(rig.flushed(), b"\x1b]52;c;aGk=\x07\x1b[>1;0;0c");
    assert_eq!(
        rig.table.outstanding().count(),
        1,
        "the second read is still open"
    );
}

#[test]
fn a_denied_read_is_answered_empty_in_order() {
    let mut rig = Rig::new(false, ReadPolicy::Deny);
    rig.queue
        .push_reply(Reply::Da2 { firmware: 0 })
        .expect("room");
    rig.feed(b"\x1b]52;c;?\x07");
    rig.queue
        .push_reply(Reply::OperatingStatusOk)
        .expect("room");
    assert!(rig.take().requests.is_empty());
    assert_eq!(rig.table.outstanding().count(), 0);
    assert_eq!(rig.flushed(), b"\x1b[>1;0;0c\x1b]52;c;\x07\x1b[0n");
}

#[test]
fn an_osc52_read_without_a_kind_reads_the_clipboard() {
    for header in ["", "x", "xyz"] {
        let mut rig = Rig::new(false, ReadPolicy::Ask);
        rig.feed(format!("\x1b]52;{header};?\x07").as_bytes());
        let drained = rig.take();
        assert!(
            matches!(
                drained.requests.as_slice(),
                [(
                    _,
                    Request::ClipboardRead {
                        location: Standard,
                        terminator: Terminator::Bel
                    }
                )]
            ),
            "{header:?}"
        );
        assert!(rig.flushed().is_empty());
    }
}

#[test]
fn an_osc5522_read_is_told_eperm_and_raises_no_event() {
    let mut rig = Rig::new(false, ReadPolicy::Ask);
    rig.feed(b"\x1b]5522;type=read;dGV4dC9wbGFpbg==\x1b\\");
    let drained = rig.take();
    assert!(drained.requests.is_empty() && drained.writes.is_empty());
    assert_eq!(rig.flushed(), b"\x1b]5522;type=read:status=EPERM\x1b\\");
    assert_eq!(rig.table.outstanding().count(), 0, "no count leaks");
}

#[test]
fn a_hundred_reads_queue_eight_and_the_rest_are_answered_empty_in_order() {
    let mut rig = Rig::new(false, ReadPolicy::Ask);
    rig.feed(&b"\x1b]52;c;?\x07".repeat(100));
    let drained = rig.take();
    assert_eq!(DEFAULT_MAX_READS, 8);
    assert_eq!(drained.requests.len(), 8);
    assert!(drained.requests.iter().all(|(_, r)| matches!(
        r,
        Request::ClipboardRead {
            location: Standard,
            terminator: Terminator::Bel
        }
    )));
    assert_eq!(rig.queue.len(), 100);
    assert!(
        rig.flushed().is_empty(),
        "the first slot is pending: nothing flows yet"
    );

    rig.answer(drained.requests[0].0, Resolution::Empty);
    assert_eq!(
        rig.flushed(),
        b"\x1b]52;c;\x07",
        "only the first slot is released"
    );

    rig.feed(b"\x1b]52;c;?\x07\x1b]52;c;?\x07");
    let more = rig.take();
    assert_eq!(
        more.requests.len(),
        1,
        "the freed slot takes one read; the next is refused"
    );
    assert_eq!(rig.table.outstanding().count(), 8);
    assert_eq!(rig.queue.len(), 101);

    for (id, _) in drained.requests.iter().skip(1).chain(more.requests.iter()) {
        rig.answer(*id, Resolution::Empty);
    }
    assert_eq!(rig.flushed(), b"\x1b]52;c;\x07".repeat(101));
}

#[test]
fn a_read_is_never_answered_without_the_host() {
    let reads: [&[u8]; 4] = [
        b"\x1b]52;c;?\x07",
        b"\x1b]52;p;?\x1b\\",
        b"\x1b]5522;type=read\x1b\\",
        b"\x1b]5522;type=read:id=x;dGV4dC9wbGFpbg==\x07",
    ];
    for read in reads {
        let mut rig = Rig::new(true, ReadPolicy::Ask);
        rig.feed(read);
        let drained = rig.take();
        assert!(drained.writes.is_empty(), "{read:?}");
        let out = rig.flushed();
        assert!(
            out.is_empty() || out.starts_with(b"\x1b]5522;type=read:status=EPERM"),
            "no 52 answer before the host resolves the request: {read:?} gave {out:?}"
        );
        if drained.requests.is_empty() {
            assert!(
                read.starts_with(b"\x1b]5522;"),
                "only an OSC 5522 read has no request"
            );
        }
    }
}

/// Stream events as text, with consecutive `Data` slices joined.
#[derive(Default)]
struct Log(Vec<String>);

impl Sink for Log {
    fn event(&mut self, event: Event<'_>) -> Flow {
        let Event::Stream(stream) = event else {
            return Flow::Continue;
        };
        match stream {
            StreamEvent::Begin(kind) => self.0.push(format!("begin {kind:?}")),
            StreamEvent::Data(bytes) => {
                let text = String::from_utf8_lossy(bytes).into_owned();
                match self.0.last_mut() {
                    Some(last) if last.starts_with("data ") => last.push_str(&text),
                    _ => self.0.push(format!("data {text}")),
                }
            }
            StreamEvent::End(terminator) => self.0.push(format!("end {terminator:?}")),
            StreamEvent::Abort(reason) => self.0.push(format!("abort {reason:?}")),
        }
        Flow::Continue
    }
}

#[test]
fn the_parser_hands_over_the_bytes_after_the_osc_number() {
    let mut parser = Parser::new();
    let mut log = Log::default();
    parser.feed(
        b"\x1b]52;c;aGk=\x07\x1b]5522;type=read\x1b\\\x1b]1337;Copy=:aGk=\x07",
        &ValidatedLimits::DEFAULT,
        &mut log,
    );
    assert_eq!(
        log.0,
        [
            "begin Osc52",
            "data c;aGk=",
            "end Bel",
            "begin Osc5522",
            "data type=read",
            "end St",
            "begin Osc1337",
            "data Copy=:aGk=",
            "end Bel",
        ]
    );
}

#[test]
fn a_write_at_the_parser_budget_succeeds_and_one_group_over_is_dropped() {
    // The parser budget of an OSC 52 string is 8 MiB counted from `c;`, so the largest payload
    // is 2,097,151 groups; the machine's own 6 MiB cap is the second line of defence.
    let mut rig = Rig::new(true, ReadPolicy::Deny);
    let groups = (8 * 1024 * 1024 - 2) / 4;
    for (n, written) in [(groups, true), (groups + 1, false)] {
        let mut bytes = b"\x1b]52;c;".to_vec();
        bytes.extend("QUFB".repeat(n).bytes());
        bytes.push(0x07);
        rig.feed(&bytes);
        let writes = rig.take().writes;
        assert_eq!(writes.len(), usize::from(written), "{n} groups");
        if written {
            assert_eq!(writes[0].text.as_ref().map(String::len), Some(n * 3));
        }
    }
    rig.feed(&osc52("c", &b64(b"ok")));
    assert_eq!(
        rig.take().writes,
        [write_of(Standard, "ok")],
        "the stream recovered"
    );
}
