//! OSC 52, OSC 1337 Copy and OSC 5522 bytes in; replies and clipboard
//! events out, against the real libghostty.

use tililix_vt::callbacks::Replies;
use tililix_vt::clipboard::{ClipboardTarget, ClipboardWrite};
use tililix_vt::{Terminal, TerminalEvent};

/// A terminal with clipboard writes and reads allowed or denied.
fn terminal(writes: bool, reads: bool) -> Terminal {
    let term = Terminal::new(24, 80, 100).expect("terminal creation");
    let clipboard = term.clipboard_shared();
    clipboard.set_writes_denied(!writes);
    clipboard.set_reads_denied(!reads);
    term
}

/// The replies and events one feed of `bytes` produces.
fn feed(term: &mut Terminal, bytes: &[u8]) -> (Vec<Vec<u8>>, Vec<TerminalEvent>) {
    term.feed(bytes);
    let mut replies = Replies::default();
    term.drain_write_pty_into(&mut replies);
    let mut events = Vec::new();
    term.drain_events_into(&mut events);
    (replies.iter().map(<[u8]>::to_vec).collect(), events)
}

fn written(target: ClipboardTarget, text: Option<&str>) -> TerminalEvent {
    TerminalEvent::ClipboardWrite(ClipboardWrite {
        target,
        text: text.map(str::to_owned),
    })
}

/// Whether `haystack` holds `needle` anywhere.
fn has(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

/// One OSC 5522 write transaction of `data` under `mime`, both base64.
fn kitty_write(mime: &str, data: &str) -> Vec<u8> {
    format!(
        "\x1b]5522;type=write\x1b\\\x1b]5522;type=wdata:mime={mime};{data}\x1b\\\x1b]5522;type=wdata\x1b\\"
    )
    .into_bytes()
}

#[test]
fn osc52_and_osc1337_writes_reach_the_event() {
    let mut term = terminal(true, false);
    for request in [
        &b"\x1b]52;c;aGVsbG8=\x07"[..],
        b"\x1b]52;c;aGVsbG8=\x1b\\",
        b"\x1b]1337;Copy=:aGVsbG8=\x07",
    ] {
        let (replies, events) = feed(&mut term, request);
        assert!(replies.is_empty(), "{request:?}: {replies:?}");
        assert_eq!(
            events,
            [written(ClipboardTarget::Clipboard, Some("hello"))],
            "{request:?}"
        );
    }
}

#[test]
fn selection_and_primary_writes_share_the_primary_target() {
    let mut term = terminal(true, false);
    for request in [&b"\x1b]52;s;Y2Fmw6k=\x07"[..], b"\x1b]52;p;Y2Fmw6k=\x07"] {
        let (_, events) = feed(&mut term, request);
        assert_eq!(
            events,
            [written(ClipboardTarget::Primary, Some("café"))],
            "{request:?}"
        );
    }
}

#[test]
fn an_empty_osc52_payload_is_a_clear() {
    let mut term = terminal(true, false);
    let (_, events) = feed(&mut term, b"\x1b]52;c;\x07");
    assert_eq!(events, [written(ClipboardTarget::Clipboard, None)]);
}

#[test]
fn an_osc5522_write_with_charset_text_is_done() {
    let mut term = terminal(true, false);
    // text/plain;charset=utf-8, "Ghost".
    let (replies, events) = feed(
        &mut term,
        &kitty_write("dGV4dC9wbGFpbjtjaGFyc2V0PXV0Zi04", "R2hvc3Q="),
    );
    assert_eq!(events, [written(ClipboardTarget::Clipboard, Some("Ghost"))]);
    assert_eq!(replies.len(), 1, "{replies:?}");
    assert!(has(&replies[0], b"status=DONE"), "{replies:?}");
}

#[test]
fn a_write_without_utf8_text_raises_no_event() {
    let mut term = terminal(true, false);
    for (mime, data) in [
        ("dGV4dC9odG1s", "PGI+aGk8L2I+"), // text/html only
        ("dGV4dC9wbGFpbg==", "//4="),     // text/plain, bytes FF FE
    ] {
        let (replies, events) = feed(&mut term, &kitty_write(mime, data));
        assert!(events.is_empty(), "{mime}: {events:?}");
        assert!(
            replies.len() == 1 && has(&replies[0], b"status=EINVAL"),
            "{mime}: {replies:?}"
        );
    }
    let (replies, events) = feed(&mut term, b"\x1b]52;c;//4=\x07");
    assert!(
        events.is_empty() && replies.is_empty(),
        "{events:?} {replies:?}"
    );
}

#[test]
fn denied_writes_raise_no_event_and_osc5522_is_told_eperm() {
    let mut term = terminal(false, false);
    let (replies, events) = feed(&mut term, b"\x1b]52;c;aGVsbG8=\x07");
    assert!(
        events.is_empty() && replies.is_empty(),
        "{events:?} {replies:?}"
    );
    let (replies, events) = feed(&mut term, &kitty_write("dGV4dC9wbGFpbg==", "R2hvc3Q="));
    assert!(events.is_empty(), "{events:?}");
    assert!(
        replies.len() == 1 && has(&replies[0], b"status=EPERM"),
        "{replies:?}"
    );
}

#[test]
fn da1_advertises_the_clipboard_only_while_writes_are_allowed() {
    let mut term = terminal(true, false);
    assert_eq!(
        feed(&mut term, b"\x1b[c").0,
        [b"\x1b[?62;1;6;22;52c".to_vec()]
    );
    term.clipboard_shared().set_writes_denied(true);
    assert_eq!(feed(&mut term, b"\x1b[c").0, [b"\x1b[?62;1;6;22c".to_vec()]);
}
