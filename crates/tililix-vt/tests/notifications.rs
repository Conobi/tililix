//! OSC 9, OSC 777 and OSC 9;4 bytes in, `TerminalEvent`s out.

use tililix_vt::{ProgressState, Terminal, TerminalEvent};

/// Events queued by a fresh terminal after it parses `bytes`.
fn events_of(bytes: &[u8]) -> Vec<TerminalEvent> {
    let mut term = Terminal::new(24, 80, 100).expect("terminal creation");
    term.feed(bytes);
    drained(&mut term)
}

/// Every event queued since the last drain.
fn drained(term: &mut Terminal) -> Vec<TerminalEvent> {
    let mut events = Vec::new();
    term.drain_events_into(&mut events);
    events
}

fn notification(title: &str, body: &str) -> TerminalEvent {
    TerminalEvent::DesktopNotification {
        title: title.into(),
        body: body.into(),
    }
}

fn notification_count(events: &[TerminalEvent]) -> usize {
    events
        .iter()
        .filter(|e| matches!(e, TerminalEvent::DesktopNotification { .. }))
        .count()
}

#[test]
fn osc9_notification_with_bel_and_st() {
    assert_eq!(
        events_of(b"\x1b]9;Build done\x07"),
        vec![notification("", "Build done")]
    );
    assert_eq!(
        events_of(b"\x1b]9;Build done\x1b\\"),
        vec![notification("", "Build done")]
    );
}

#[test]
fn osc777_notify_keeps_semicolons_in_body() {
    assert_eq!(
        events_of(b"\x1b]777;notify;Title;Body;with;semicolons\x07"),
        vec![notification("Title", "Body;with;semicolons")]
    );
}

#[test]
fn invalid_utf8_is_replaced_not_dropped() {
    assert_eq!(
        events_of(b"\x1b]777;notify;T\xff;B\x07"),
        vec![notification("T\u{FFFD}", "B")]
    );
}

#[test]
fn conemu_payloads_never_become_notifications() {
    let sequences: [&[u8]; 11] = [
        b"\x1b]9;1\x07",
        b"\x1b]9;7\x07",
        b"\x1b]9;4\x07",
        b"\x1b]9;4;5\x07",
        b"\x1b]9;42;payload\x07",
        b"\x1b]9;12\x07",
        b"\x1b]9;12;x\x07",
        b"\x1b]9;1;10\x07",
        b"\x1b]9;7;touch /tmp/tililix-should-not-exist\x07",
        b"\x1b]9;9;/etc\x07",
        b"\x1b]9;4;1;50\x07",
    ];
    for seq in sequences {
        let events = events_of(seq);
        assert_eq!(
            notification_count(&events),
            0,
            "{:?} produced {events:?}",
            String::from_utf8_lossy(seq)
        );
    }
}

#[test]
fn leading_digits_without_semicolon_still_notify() {
    assert_eq!(
        events_of(b"\x1b]9;3 tests failed\x07"),
        vec![notification("", "3 tests failed")]
    );
    assert_eq!(
        events_of(b"\x1b]9;2026-10-04 backup done\x07"),
        vec![notification("", "2026-10-04 backup done")]
    );
}

#[test]
fn osc9_4_states_map_to_progress() {
    use ProgressState::*;
    let cases: [(&[u8], ProgressState); 9] = [
        (b"\x1b]9;4;0\x07", Remove),
        (b"\x1b]9;4;1;42\x07", Set(42)),
        (b"\x1b]9;4;1\x07", Set(0)),
        (b"\x1b]9;4;2\x07", Error(None)),
        (b"\x1b]9;4;2;7\x07", Error(Some(7))),
        (b"\x1b]9;4;3\x07", Indeterminate),
        (b"\x1b]9;4;4\x07", Paused(None)),
        (b"\x1b]9;4;4;75\x1b\\", Paused(Some(75))),
        (b"\x1b]9;4;0;\x1b\\", Remove),
    ];
    for (seq, expected) in cases {
        assert_eq!(
            events_of(seq),
            vec![TerminalEvent::Progress(expected)],
            "{:?}",
            String::from_utf8_lossy(seq)
        );
    }
}

#[test]
fn progress_percentage_is_clamped() {
    assert_eq!(
        events_of(b"\x1b]9;4;1;150\x07"),
        vec![TerminalEvent::Progress(ProgressState::Set(100))]
    );
    assert_eq!(
        events_of(b"\x1b]9;4;2;999\x07"),
        vec![TerminalEvent::Progress(ProgressState::Error(Some(100)))]
    );
}

#[test]
fn sequence_split_across_feeds_emits_once() {
    let mut term = Terminal::new(24, 80, 100).expect("terminal creation");
    term.feed(b"\x1b]777;notify;Ti");
    assert!(drained(&mut term).is_empty());
    term.feed(b"tle;Body\x07");
    assert_eq!(drained(&mut term), vec![notification("Title", "Body")]);
}

#[test]
fn callbacks_still_reach_a_moved_terminal() {
    // Into a Vec, out of it, into a Box: the userdata pointer libghostty-vt
    // holds must survive every move of the owning `Terminal`.
    let mut terminals = Vec::new();
    terminals.push(Terminal::new(24, 80, 100).expect("terminal creation"));
    let mut moved = Box::new(terminals.pop().expect("one terminal"));
    moved.feed(b"\x07\x1b]9;Moved\x07");
    let events = drained(&mut moved);
    assert!(events.contains(&TerminalEvent::Bell), "{events:?}");
    assert!(events.contains(&notification("", "Moved")), "{events:?}");
}
