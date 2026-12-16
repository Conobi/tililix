//! Notifications (OSC 9 plain, OSC 777), the ConEmu forms, progress.

use super::decode;
use crate::parser::action::{Action, PromptKind, PromptMark};
use crate::parser::protocol::{Notification, ProgressState};
use crate::parser::registry::{Decoded, Skip};
use std::borrow::Cow;

fn note<'a>(title: &'a str, body: &'a str) -> Decoded<'a> {
    Ok(Action::Notify(Notification {
        title: Cow::Borrowed(title),
        body: Cow::Borrowed(body),
    }))
}

#[test]
fn plain_notification_has_an_empty_title() {
    assert_eq!(decode(9, b"Build done"), note("", "Build done"));
    assert_eq!(decode(9, b"H"), note("", "H"));
    // Leading digits without a `;` after them are text, not ConEmu.
    for text in ["3 tests failed", "2026-10-04 backup done", "1a", "x1"] {
        assert_eq!(decode(9, text.as_bytes()), note("", text), "{text:?}");
    }
}

#[test]
fn rxvt_notify_forms() {
    assert_eq!(decode(777, b"notify;Title;Body"), note("Title", "Body"));
    assert_eq!(
        decode(777, b"notify;Title;Body;with;semicolons"),
        note("Title", "Body;with;semicolons")
    );
    assert_eq!(decode(777, b"notify;T;"), note("T", ""));
    for bad in [
        &b""[..],
        b"notify",
        b"notify;T",
        b"other;a;b",
        b"Notify;a;b",
        b"notify;;",
    ] {
        assert_eq!(decode(777, bad), Err(Skip::Malformed), "{bad:?}");
    }
}

#[test]
fn invalid_utf8_is_replaced_not_dropped() {
    assert_eq!(decode(777, b"notify;T\xff;B"), note("T\u{FFFD}", "B"));
    assert_eq!(decode(9, b"\xff"), note("", "\u{FFFD}"));
}

#[test]
fn valid_text_is_borrowed() {
    let Ok(Action::Notify(n)) = decode(9, b"fine") else {
        panic!("no notification");
    };
    assert!(matches!(n.body, Cow::Borrowed(_)));
    let Ok(Action::Notify(n)) = decode(9, b"\xff") else {
        panic!("no notification");
    };
    assert!(matches!(n.body, Cow::Owned(_)));
}

#[test]
fn lossy_expansion_is_at_most_three_times() {
    let payload = vec![0xFFu8; 4096]; // the OSC 9 budget
    let Ok(Action::Notify(n)) = decode(9, &payload) else {
        panic!("no notification");
    };
    // 12,288 bytes: above the effects layer's 8192-byte cap, which is what refuses it.
    assert_eq!(n.body.len(), 3 * 4096);
}

#[test]
fn empty_notification_is_malformed() {
    assert_eq!(decode(9, b""), Err(Skip::Malformed));
    assert_eq!(decode(777, b"notify;;"), Err(Skip::Malformed));
}

#[test]
fn residue_with_a_title_is_a_notification() {
    assert_eq!(decode(777, b"notify;Build;1"), note("Build", "1"));
}

fn progress(state: ProgressState) -> Decoded<'static> {
    Ok(Action::Progress(state))
}

fn prompt_start() -> Decoded<'static> {
    Ok(Action::Prompt(PromptMark {
        kind: PromptKind::PromptStart,
        prompt_line: None,
        redraw: None,
        exit_code: None,
        aid: None,
        continuation: false,
    }))
}

#[test]
fn conemu_residue_is_dropped() {
    // Payloads libghostty cannot decode as ConEmu and would show as notifications; the app drops them today.
    for body in [
        "1",
        "7",
        "9",
        "11",
        "100",
        "10;4",
        "4;5",
        "4;9",
        "4;",
        "42;payload",
        "0;",
        "4",
    ] {
        assert_eq!(decode(9, body.as_bytes()), Err(Skip::Malformed), "{body:?}");
    }
}

#[test]
fn conemu_actions_are_never_acted_on() {
    for body in [
        "1;100",
        "1;",
        "10",
        "10;0",
        "10;1",
        "10;2",
        "10;3",
        "11;note",
        "2;box",
        "3;",
        "3;tab",
        "5",
        "5;x",
        "5x",
        "6;macro",
        "7;touch /tmp/x",
        "8;HOME",
    ] {
        assert_eq!(decode(9, body.as_bytes()), Err(Skip::Ignored), "{body:?}");
    }
}

#[test]
fn prompt_start_form() {
    // libghostty accepts anything after `9;12`.
    assert_eq!(decode(9, b"12"), prompt_start());
    assert_eq!(decode(9, b"12;x"), prompt_start());
    assert_eq!(decode(9, b"12abc"), prompt_start());
}

#[test]
fn pwd_form() {
    assert_eq!(decode(9, b"9;/home/me"), Ok(Action::Pwd(b"/home/me")));
    assert_eq!(decode(9, b"9;"), Ok(Action::Pwd(b"")));
    assert_eq!(decode(9, b"9;\xff"), Ok(Action::Pwd(b"\xff"))); // raw, untrusted
    assert_eq!(decode(9, b"9x"), note("", "9x"));
}

#[test]
fn progress_states() {
    use ProgressState::*;
    let cases: &[(&[u8], ProgressState)] = &[
        (b"4;0", Remove),
        (b"4;0;", Remove),
        (b"4;1;42", Set(42)),
        (b"4;1", Set(0)),
        (b"4;2", Error(None)),
        (b"4;2;7", Error(Some(7))),
        (b"4;3", Indeterminate),
        (b"4;3;50", Indeterminate),
        (b"4;4", Paused(None)),
        (b"4;4;75", Paused(Some(75))),
    ];
    for (body, want) in cases {
        assert_eq!(
            decode(9, body),
            progress(*want),
            "{:?}",
            String::from_utf8_lossy(body)
        );
    }
}

#[test]
fn progress_clamp_and_quirks() {
    use ProgressState::*;
    let cases: &[(&[u8], ProgressState)] = &[
        (b"4;1;150", Set(100)),
        (b"4;2;999", Error(Some(100))),
        (b"4;4;100", Paused(Some(100))),
        (b"4;10", Set(0)), // `data[3]` is not `;`: libghostty keeps the default
        (b"4;1;", Set(0)),
        (b"4;2;x", Error(None)),
        (b"4;1;4_2", Set(0)), // digit separators are not digits
        (b"4;1;-5", Set(0)),
        (b"4;1;+5", Set(0)), // a deliberate difference from libghostty
        (b"4;2;99999999999999999999999", Error(None)), // overflows: no value
    ];
    for (body, want) in cases {
        assert_eq!(
            decode(9, body),
            progress(*want),
            "{:?}",
            String::from_utf8_lossy(body)
        );
    }
}

#[test]
fn percent_overflow_is_none() {
    use crate::parser::osc::notify::percent;
    assert_eq!(percent(b""), None);
    assert_eq!(percent(b"99999999999999999999"), None);
    assert_eq!(percent(b"18446744073709551615"), Some(100));
    assert_eq!(percent(b"18446744073709551616"), None);
    assert_eq!(percent(b"007"), Some(7));
}

#[test]
fn progress_payload_bound() {
    use ProgressState::*;
    let at = format!("4;1;{}7", "0".repeat(59)); // 64 bytes
    assert_eq!(decode(9, at.as_bytes()), progress(Set(7)));
    let over = format!("4;1;{}7", "0".repeat(60)); // 65 bytes
    assert_eq!(decode(9, over.as_bytes()), Err(Skip::Malformed));
    let bad_state = format!("4;9;{}", "0".repeat(70));
    assert_eq!(decode(9, bad_state.as_bytes()), Err(Skip::Malformed));
}
